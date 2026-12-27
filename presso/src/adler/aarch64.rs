//! Adler-32 runs with NEON (the aarch64 baseline), 16 bytes a step, shaped as `super::x86`:
//! pairwise widening adds sum the bytes, widening multiplies weight them by place.

use core::arch::aarch64::*;

use super::{Adler, MAX_RUN};

/// The longest run the kernel takes: whole 16 byte steps within [`MAX_RUN`].
const RUN: usize = MAX_RUN / 16 * 16;

/// Folds in the whole 16 byte steps of `bytes`; gives back the rest.
pub(super) fn update<'a>(adler: &mut Adler, bytes: &'a [u8]) -> &'a [u8] {
    let whole = bytes.len() / 16 * 16;
    let (body, rest) = bytes.split_at(whole);
    for run in body.chunks(RUN) {
        let (sum, weighted) = neon(run);
        adler.fold(run.len(), sum, weighted);
    }
    rest
}

fn neon(run: &[u8]) -> (u64, u64) {
    const HIGH: [u8; 8] = [16, 15, 14, 13, 12, 11, 10, 9];
    const LOW: [u8; 8] = [8, 7, 6, 5, 4, 3, 2, 1];
    let (steps, _) = run.as_chunks::<16>();
    // SAFETY: NEON is the aarch64 baseline; every load reads 8 or 16 bytes that are there.
    unsafe {
        let first = vld1_u8(HIGH.as_ptr());
        let second = vld1_u8(LOW.as_ptr());
        let (mut sums, mut weighted, mut before) = (vdupq_n_u32(0), vdupq_n_u32(0), vdupq_n_u32(0));
        for step in steps {
            let bytes = vld1q_u8(step.as_ptr());
            before = vaddq_u32(before, sums);
            sums = vpadalq_u16(sums, vpaddlq_u8(bytes));
            weighted = vpadalq_u16(weighted, vmull_u8(vget_low_u8(bytes), first));
            weighted = vpadalq_u16(weighted, vmull_u8(vget_high_u8(bytes), second));
        }
        (
            vaddlvq_u32(sums),
            16 * vaddlvq_u32(before) + vaddlvq_u32(weighted),
        )
    }
}
