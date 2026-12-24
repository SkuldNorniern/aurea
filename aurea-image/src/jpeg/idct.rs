//! Inverse DCT of 8 by 8 samples, eight rows or columns at a time.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::lane::Lane;
use core::array;

/// Bits that coefficients and samples have after the point.
const POINT: u32 = 4;

/// Shifts samples to 0 to 255, and rounds.
const MIDDLE: i16 = (128 << POINT) + (1 << (POINT - 1));

/// Half of `cos(n pi / 16)` in 65536ths, both directions together scale by a quarter.
const C1: i16 = 32138;
const C2: i16 = 30274;
const C3: i16 = 27246;
const C4: i16 = 23170;
const C5: i16 = 18205;
const C6: i16 = 12540;
const C7: i16 = 6393;

/// A coefficient times its step, as the transforms here take it. No picture has larger ones than
/// fit.
#[inline(always)]
pub(super) fn scaled(coefficient: i32, step: u16) -> i16 {
    (coefficient.saturating_mul(step.into()).clamp(-2048, 2047) << POINT) as i16
}

/// Writes the samples that the [`scaled`] coefficients in `block` stand for, one column after
/// the other, to eight rows of `out`, `stride` apart.
pub(super) fn idct(block: &[i16; 64], out: &mut [u8], stride: usize) {
    let columns = block.as_chunks().0;
    let columns = array::from_fn(|at| Lane::load(&columns[at]));
    let rows = inverse(Lane::turned(inverse(columns)));
    for (out, row) in out.chunks_mut(stride).zip(rows) {
        if let Some(out) = out.first_chunk_mut() {
            row.sum(Lane::all(MIDDLE)).sixteenth().bytes(out);
        }
    }
}

/// [`idct`] for a block with only its first coefficient: all samples are alike.
pub(super) fn idct_flat(first: i16, out: &mut [u8], stride: usize) {
    let sample = ((i32::from(first) + 4) >> 3) as i16;
    let sample = (sample.saturating_add(MIDDLE) >> POINT).clamp(0, 255) as u8;
    for row in out.chunks_mut(stride).take(8) {
        row[..8].fill(sample);
    }
}

/// `x` and `y` times their factors. Taking the second away negated makes up for the first being
/// rounded down.
#[inline(always)]
fn both(x: Lane, by: i16, y: Lane, other: i16) -> Lane {
    x.part(by).difference(y.part(-other))
}

/// The even coefficients give the part alike on both sides of the middle, the odd ones the part
/// that changes sign.
#[inline(always)]
fn inverse([a, b, c, d, e, f, g, h]: [Lane; 8]) -> [Lane; 8] {
    let (flat, bent) = (both(a, C4, e, C4), both(a, C4, e, -C4));
    let (wide, narrow) = (both(c, C2, g, C6), both(c, C6, g, -C2));
    let even = [
        flat.sum(wide),
        bent.sum(narrow),
        bent.difference(narrow),
        flat.difference(wide),
    ];
    let odd = [
        both(b, C1, d, C3).sum(both(f, C5, h, C7)),
        both(b, C3, d, -C7).sum(both(f, -C1, h, -C5)),
        both(b, C5, d, -C1).sum(both(f, C7, h, C3)),
        both(b, C7, d, -C5).sum(both(f, C3, h, -C1)),
    ];
    array::from_fn(|at| {
        if at < 4 {
            even[at].sum(odd[at])
        } else {
            even[7 - at].difference(odd[7 - at])
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f64::consts::PI;

    /// The definition of the transform, term by term.
    #[allow(clippy::suboptimal_flops)]
    fn defined(block: &[i16; 64], x: usize, y: usize) -> f64 {
        let part = |at: usize, n: usize| {
            let scale = if n == 0 { 0.5_f64.sqrt() } else { 1.0 };
            scale * ((2 * at + 1) as f64 * n as f64 * PI / 16.0).cos()
        };
        let terms = (0..64).map(|n| f64::from(block[n]) * part(x, n / 8) * part(y, n % 8));
        terms.sum::<f64>() / 4.0 + 128.0
    }

    #[test]
    fn it_is_the_transform_the_standard_defines() {
        let mut state = 1_u32;
        for _ in 0..50 {
            let block = array::from_fn(|at| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // less in the higher ones, as pictures have
                ((state >> 24) as i16 - 128) / (at as i16 / 4 + 1)
            });
            let mut out = [0; 64];
            idct(&block.map(|x| scaled(x.into(), 1)), &mut out, 8);
            for (at, &got) in out.iter().enumerate() {
                let want = defined(&block, at % 8, at / 8).clamp(0.0, 255.0);
                assert!((f64::from(got) - want).abs() < 0.8, "{got} for {want}");
            }
        }
    }

    #[test]
    fn a_flat_block_is_the_same_both_ways() {
        for first in -1100..1100 {
            let mut block = [0; 64];
            block[0] = scaled(first, 1);
            let (mut whole, mut flat) = ([0; 64], [0; 64]);
            idct(&block, &mut whole, 8);
            idct_flat(block[0], &mut flat, 8);
            let apart = whole.iter().zip(&flat).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(apart <= Some(1), "{first}");
        }
    }
}
