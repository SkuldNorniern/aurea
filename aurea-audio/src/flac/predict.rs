//! Predictions of a sample from the ones before it. A block holds what is left after them.

use core::array::from_fn;

/// Predicts from a curve through the last `order` samples, 4 at most.
pub(super) fn fixed(order: usize, block: &mut [i32]) {
    const CURVES: [&[i32]; 5] = [&[], &[1], &[2, -1], &[3, -3, 1], &[4, -6, 4, -1]];
    // no curve needs more than 3 bits more than a sample of 25
    linear(CURVES[order], 0, 28, block);
}

/// Predicts from the last samples times `factors`, the latest first, the sum shifted by `shift`.
/// A product takes `width` bits.
pub(super) fn linear(factors: &[i32], shift: u32, width: u32, block: &mut [i32]) {
    // each doubling of the factors adds a bit to the sum
    let is_narrow = width + factors.len().next_power_of_two().trailing_zeros() <= 32;
    match factors.len() {
        0 => {}
        1..=4 => run::<4>(factors, shift, is_narrow, block),
        5..=8 => run::<8>(factors, shift, is_narrow, block),
        9..=12 => run::<12>(factors, shift, is_narrow, block),
        13..=16 => run::<16>(factors, shift, is_narrow, block),
        _ => run::<32>(factors, shift, is_narrow, block),
    }
}

fn run<const N: usize>(factors: &[i32], shift: u32, is_narrow: bool, block: &mut [i32]) {
    let order = factors.len();
    // the earliest first, after zeros
    let factors: [i32; N] = from_fn(|at| {
        let back = N - 1 - at;
        if back < order { factors[back] } else { 0 }
    });
    let mut last = [0; N];
    let first = &block[..order.min(block.len())];
    last[N - first.len()..].copy_from_slice(first);
    for left in block.iter_mut().skip(order) {
        let predicted = if is_narrow {
            let pairs = last.iter().zip(&factors);
            pairs.fold(0_i32, |sum, (x, factor)| {
                sum.wrapping_add(x.wrapping_mul(*factor))
            }) >> shift
        } else {
            let pairs = last.iter().zip(&factors);
            let sum: i64 = pairs
                .map(|(x, factor)| i64::from(*x) * i64::from(*factor))
                .sum();
            // the low bits are what the encoder kept
            #[allow(clippy::cast_possible_truncation)]
            let low = (sum >> shift) as i32;
            low
        };
        *left = left.wrapping_add(predicted);
        last.copy_within(1.., 0);
        last[N - 1] = *left;
    }
}
