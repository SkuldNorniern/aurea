//! The inverse Walsh-Hadamard transform of the Y2 block and the inverse DCT of each 4x4 block
//! (RFC 6386 section 14). Intermediate values wrap at 16 bits, as in the reference decoder.
#![allow(clippy::cast_possible_truncation)]

use crate::common::lane::{Lane, Samples, Short};
use crate::common::sample::by_eight;

/// Inverts the Y2 block: 16 coefficients in, the 16 luma DC values out, in raster order.
pub(super) fn walsh(input: &[i16; 16]) -> [i16; 16] {
    let pass = |i: [i32; 4]| {
        let (a, b, c, d) = (i[0] + i[3], i[1] + i[2], i[1] - i[2], i[0] - i[3]);
        [a + b, c + d, a - b, d - c]
    };
    let mut rows = [[0; 4]; 4];
    for column in 0..4 {
        let out = pass([0, 4, 8, 12].map(|row| i32::from(input[row + column])));
        for (row, value) in rows.iter_mut().zip(out) {
            row[column] = i32::from(value as i16);
        }
    }
    let mut out = [0; 16];
    for (out, row) in out.as_chunks_mut::<4>().0.iter_mut().zip(rows) {
        *out = pass(row).map(|value| ((value + 3) >> 3) as i16);
    }
    out
}

/// `sqrt(2) * cos(pi / 8) - 1` and `sqrt(2) * sin(pi / 8) - 1`, in 16 bits after the point.
const COS: i16 = 20091;
const SIN: i16 = -30068;

#[inline(always)]
fn dct_pass([a, b, c, d]: [Short; 4]) -> [Short; 4] {
    let cos = |value: Short| value.plus(value.times_high(COS));
    let sin = |value: Short| value.plus(value.times_high(SIN));
    let (sum, step) = (a.plus(c), a.minus(c));
    let (low, high) = (sin(b).minus(cos(d)), cos(b).plus(sin(d)));
    [
        sum.plus(high),
        step.plus(low),
        step.minus(low),
        sum.minus(high),
    ]
}

/// Adds the inverse DCT of one 4x4 block, or two beside each other, to the samples at `at` in
/// `plane`. `ends` are where their tokens end, 0 for a block without any.
#[inline]
pub(super) fn add<const N: usize>(
    plane: &mut [u8],
    stride: usize,
    at: usize,
    blocks: &[[i16; 16]; N],
    ends: [u8; N],
) {
    let most = ends.into_iter().max().unwrap_or(0);
    if most == 0 {
        return;
    }
    let row = |row: usize| {
        let half = |block: usize| {
            let four = blocks.get(block).map_or([0; 4], |block| {
                [0, 1, 2, 3].map(|column| block[4 * row + column])
            });
            four.map(i16::cast_unsigned)
        };
        Short::load_halves(&half(0), &half(1))
    };
    let half = Short::all(4);
    let rows = if most == 1 {
        let first = |block: usize| blocks.get(block).map_or(0, |block| i32::from(block[0]));
        let (one, other) = (first(0), first(1));
        let all = Short::new([one, one, one, one, other, other, other, other]);
        [all.plus(half).right::<3>(); 4]
    } else {
        let rows = dct_pass([row(0), row(1), row(2), row(3)]);
        let [a, b, c, d] = Short::turned_fours(rows);
        let columns = dct_pass([a.plus(half), b, c, d]);
        Short::turned_fours(columns.map(|lane| lane.right::<3>()))
    };
    for (line, row) in plane[at..].chunks_mut(stride).zip(rows) {
        by_eight(&mut line[..4 * N], |line| {
            Short::load_bytes(line).plus(row).store_bytes(line);
        });
    }
}
