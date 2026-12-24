//! Inverse DCT of 8 by 8 samples, eight rows or columns at a time.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use core::array;

type Lane = [i16; 8];

/// Bits that coefficients and samples have after the point.
const POINT: u32 = 4;

/// Half of `cos(n pi / 16)` in 65536ths, both directions together scale by a quarter.
const C1: i32 = 32138;
const C2: i32 = 30274;
const C3: i32 = 27246;
const C4: i32 = 23170;
const C5: i32 = 18205;
const C6: i32 = 12540;
const C7: i32 = 6393;

/// A coefficient times its step, as the transforms here take it. No picture has larger ones than
/// fit.
#[inline(always)]
pub(super) fn scaled(coefficient: i32, step: u16) -> i16 {
    (coefficient.saturating_mul(step.into()).clamp(-2048, 2047) << POINT) as i16
}

/// Writes the samples that the [`scaled`] coefficients in `block` stand for, one column after
/// the other, to eight rows of `out`, `stride` apart.
pub(super) fn idct(block: &[i16; 64], out: &mut [u8], stride: usize) {
    let mut lanes = array::from_fn(|v| array::from_fn(|u| block[v * 8 + u]));
    pass(&mut lanes);
    turn(&mut lanes);
    pass(&mut lanes);
    for (row, lane) in out.chunks_mut(stride).zip(lanes) {
        for (out, sample) in row[..8].iter_mut().zip(lane) {
            *out = to_byte(sample);
        }
    }
}

/// [`idct`] for a block with only its first coefficient: all samples are alike.
pub(super) fn idct_flat(first: i16, out: &mut [u8], stride: usize) {
    let sample = to_byte(((i32::from(first) + 4) >> 3) as i16);
    for row in out.chunks_mut(stride).take(8) {
        row[..8].fill(sample);
    }
}

/// Shifts to 0 to 255 and rounds.
#[inline(always)]
fn to_byte(sample: i16) -> u8 {
    const MIDDLE: i16 = (128 << POINT) + (1 << (POINT - 1));
    (sample.saturating_add(MIDDLE) >> POINT).clamp(0, 255) as u8
}

/// Transforms along the lanes. Compilers only find the steps for eight at once
/// when both passes are apart.
#[inline(never)]
fn pass(lanes: &mut [Lane; 8]) {
    *lanes = inverse(*lanes);
}

/// Rows become columns: each round takes both halves in turns.
#[inline(never)]
fn turn(lanes: &mut [Lane; 8]) {
    for _ in 0..3 {
        let [a, b, c, d, e, f, g, h] = *lanes;
        let [a, b] = [mixed(a, e), mixed(b, f)];
        let [c, d] = [mixed(c, g), mixed(d, h)];
        *lanes = [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]];
    }
}

#[inline(always)]
fn mixed(a: Lane, b: Lane) -> [Lane; 2] {
    [
        [a[0], b[0], a[1], b[1], a[2], b[2], a[3], b[3]],
        [a[4], b[4], a[5], b[5], a[6], b[6], a[7], b[7]],
    ]
}

#[inline(always)]
fn sum(a: Lane, b: Lane) -> Lane {
    array::from_fn(|at| a[at].saturating_add(b[at]))
}

#[inline(always)]
fn difference(a: Lane, b: Lane) -> Lane {
    array::from_fn(|at| a[at].saturating_sub(b[at]))
}

/// `x` times `factor`, rounded down. A processor has one step for it.
#[inline(always)]
fn part(x: Lane, factor: i32) -> Lane {
    array::from_fn(|at| ((i32::from(x[at]) * factor) >> 16) as i16)
}

/// `x` and `y` times their factors. Taking the second away negated makes up for the first being
/// rounded down.
#[inline(always)]
fn both(x: Lane, by: i32, y: Lane, other: i32) -> Lane {
    difference(part(x, by), part(y, -other))
}

/// The even coefficients give the part alike on both sides of the middle, the odd ones the part
/// that changes sign.
#[inline(always)]
fn inverse([a, b, c, d, e, f, g, h]: [Lane; 8]) -> [Lane; 8] {
    let (flat, bent) = (both(a, C4, e, C4), both(a, C4, e, -C4));
    let (wide, narrow) = (both(c, C2, g, C6), both(c, C6, g, -C2));
    let even = [
        sum(flat, wide),
        sum(bent, narrow),
        difference(bent, narrow),
        difference(flat, wide),
    ];
    let odd = [
        sum(both(b, C1, d, C3), both(f, C5, h, C7)),
        sum(both(b, C3, d, -C7), both(f, -C1, h, -C5)),
        sum(both(b, C5, d, -C1), both(f, C7, h, C3)),
        sum(both(b, C7, d, -C5), both(f, C3, h, -C1)),
    ];
    array::from_fn(|at| {
        if at < 4 {
            sum(even[at], odd[at])
        } else {
            difference(even[7 - at], odd[7 - at])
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
