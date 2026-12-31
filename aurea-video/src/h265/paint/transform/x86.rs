//! Transforms with AVX2, on processors that have it.

use super::{Pass, cosine};
use crate::common::avx2::Here;
use crate::common::lane::broad::{Broad, BroadSums};

/// Columns, then rows, sixteen at once. `used` tells how many of both have coefficients. Values are
/// in rows of `N`, which is 16 or 32.
#[target_feature(enable = "avx2")]
pub(in crate::h265::paint) fn whole<const N: usize>(
    here: Here,
    values: &[u16; 1024],
    done: &mut [u16; 1024],
    used: (usize, usize),
    shift: u32,
) {
    // the columns after the first step, as rows of the next one
    let mut turned = [[Broad::zero(here); N]; 2];
    let pass = Pass {
        used: used.1,
        shift: 7,
    };
    for first in (0..used.0).step_by(16) {
        let mut lanes = [Broad::zero(here); N];
        for (lane, row) in lanes.iter_mut().zip(values.chunks(N)).take(used.1) {
            if let Some(row) = row[first..].first_chunk() {
                *lane = Broad::load(here, row);
            }
        }
        cosine::<BroadSums, N>(&mut lanes, pass);
        for (rows, turned) in lanes.as_chunks().0.iter().zip(&mut turned) {
            turned[first..first + 16].copy_from_slice(&Broad::turned(rows));
        }
    }
    let pass = Pass {
        used: used.0,
        shift,
    };
    for (lanes, done) in turned.iter_mut().zip(done.chunks_mut(16 * N)).take(N / 16) {
        cosine::<BroadSums, N>(lanes, pass);
        for (at, rows) in lanes.as_chunks().0.iter().enumerate() {
            for (lane, row) in Broad::turned(rows).into_iter().zip(done.chunks_mut(N)) {
                if let Some(row) = row[16 * at..].first_chunk_mut() {
                    lane.store(row);
                }
            }
        }
    }
}
