//! Inverse DCT of 8 by 8 samples, eight rows or columns at a time.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use core::array;

type Lane = [f32; 8];

/// Half of `cos(n pi / 16)`, both directions together scale by a quarter.
const C1: f32 = 0.490_392_64;
const C2: f32 = 0.461_939_77;
const C3: f32 = 0.415_734_8;
const C4: f32 = 0.353_553_39;
const C5: f32 = 0.277_785_12;
const C6: f32 = 0.191_341_72;
const C7: f32 = 0.097_545_16;

/// Writes the samples `block` stands for, coefficients in natural order times `quant`, to eight
/// rows of `out`, `stride` apart.
pub(super) fn idct(block: &[i16; 64], quant: &[u16; 64], out: &mut [u8], stride: usize) {
    let (rows, steps) = (block.as_chunks::<8>().0, quant.as_chunks::<8>().0);
    let lanes =
        array::from_fn(|v| array::from_fn(|u| f32::from(rows[v][u]) * f32::from(steps[v][u])));
    let samples = turned(&inverse(&turned(&inverse(&lanes))));
    for (row, samples) in out.chunks_mut(stride).zip(samples) {
        for (out, sample) in row.iter_mut().zip(samples) {
            *out = to_byte(sample);
        }
    }
}

/// [`idct`] for a block with only its first coefficient: all samples are alike.
pub(super) fn idct_flat(first: i16, quant: u16, out: &mut [u8], stride: usize) {
    let sample = to_byte(f32::from(first) * f32::from(quant) / 8.0);
    for row in out.chunks_mut(stride).take(8) {
        row[..8].fill(sample);
    }
}

/// Shifts to 0 to 255 and rounds.
#[inline(always)]
fn to_byte(sample: f32) -> u8 {
    (sample + 128.5).clamp(0.0, 255.0) as i32 as u8
}

#[inline(always)]
fn turned(lanes: &[Lane; 8]) -> [Lane; 8] {
    array::from_fn(|x| array::from_fn(|y| lanes[y][x]))
}

/// The even coefficients give the part alike on both sides of the middle, the odd ones the part
/// that changes sign.
#[inline(always)]
fn inverse(x: &[Lane; 8]) -> [Lane; 8] {
    let mut out = [[0.0; 8]; 8];
    for at in 0..8 {
        let [a, b, c, d, e, f, g, h] = array::from_fn(|of| x[of][at]);
        let (sum, difference) = ((a + e) * C4, (a - e) * C4);
        let (wide, narrow) = (c * C2 + g * C6, c * C6 - g * C2);
        let even = [
            sum + wide,
            difference + narrow,
            difference - narrow,
            sum - wide,
        ];
        let odd = [
            b * C1 + d * C3 + f * C5 + h * C7,
            b * C3 - d * C7 - f * C1 - h * C5,
            b * C5 - d * C1 + f * C7 + h * C3,
            b * C7 - d * C5 + f * C3 - h * C1,
        ];
        for place in 0..4 {
            out[place][at] = even[place] + odd[place];
            out[7 - place][at] = even[place] - odd[place];
        }
    }
    out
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
        let terms = (0..64).map(|n| f64::from(block[n]) * part(x, n % 8) * part(y, n / 8));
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
            idct(&block, &[1; 64], &mut out, 8);
            for (at, &got) in out.iter().enumerate() {
                let want = defined(&block, at % 8, at / 8).clamp(0.0, 255.0);
                assert!((f64::from(got) - want).abs() < 0.51, "{got} for {want}");
            }
        }
    }

    #[test]
    fn a_flat_block_is_the_same_both_ways() {
        for first in -1100..1100 {
            let mut block = [0; 64];
            block[0] = first;
            let (mut whole, mut flat) = ([0; 64], [0; 64]);
            idct(&block, &[1; 64], &mut whole, 8);
            idct_flat(first, 1, &mut flat, 8);
            let apart = whole.iter().zip(&flat).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(apart <= Some(1), "{first}");
        }
    }
}
