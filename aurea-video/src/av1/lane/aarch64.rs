//! With NEON, which every `aarch64` processor has.

use core::arch::aarch64::*;

use super::Lane;

#[derive(Clone, Copy)]
pub(in super::super) struct Short(int16x8_t);

/// The sums of both times their factors, the first four and the last.
#[inline(always)]
fn products(a: Short, by: i32, b: Short, other: i32) -> (int32x4_t, int32x4_t) {
    let (by, other) = (by as i16, other as i16);
    // SAFETY: NEON is part of the target.
    unsafe {
        let low = vmull_n_s16(vget_low_s16(a.0), by);
        let high = vmull_n_s16(vget_high_s16(a.0), by);
        (
            vmlal_n_s16(low, vget_low_s16(b.0), other),
            vmlal_n_s16(high, vget_high_s16(b.0), other),
        )
    }
}

/// Sums of 4096ths, rounded and put together.
#[inline(always)]
fn joined(low: int32x4_t, high: int32x4_t) -> Short {
    // SAFETY: NEON is part of the target.
    unsafe {
        Short(vcombine_s16(
            vqrshrn_n_s32::<12>(low),
            vqrshrn_n_s32::<12>(high),
        ))
    }
}

impl Lane for Short {
    #[inline(always)]
    fn zero() -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vdupq_n_s16(0) })
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        // SAFETY: both halves are 16 bytes to read.
        unsafe {
            let low = vld1q_s32(values[..4].as_ptr());
            let high = vld1q_s32(values[4..].as_ptr());
            Self(vcombine_s16(vqmovn_s32(low), vqmovn_s32(high)))
        }
    }

    #[inline(always)]
    fn sum(self, other: Self, _: i32) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn difference(self, other: Self, _: i32) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqsubq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn mix(self, by: i32, other: Self, other_by: i32) -> Self {
        let (low, high) = products(self, by, other, other_by);
        joined(low, high)
    }

    #[inline(always)]
    fn mix_4([a, b, c, d]: [Self; 4], by: [i32; 4]) -> Self {
        let first = products(a, by[0], b, by[1]);
        let second = products(c, by[2], d, by[3]);
        // SAFETY: NEON is part of the target.
        unsafe { joined(vaddq_s32(first.0, second.0), vaddq_s32(first.1, second.1)) }
    }

    #[inline(always)]
    fn round(self, shift: u32, _: i32) -> Self {
        // SAFETY: NEON is part of the target. A shift to the left by less than 0 is one to the right.
        Self(unsafe { vrshlq_s16(self.0, vdupq_n_s16(-(shift as i16))) })
    }

    #[inline(always)]
    fn add_to(self, samples: &mut [u16; 8], most: u16) {
        // SAFETY: `samples` are 16 bytes to read and write.
        unsafe {
            let samples = samples.as_mut_ptr().cast::<i16>();
            let sum = vqaddq_s16(vld1q_s16(samples), vrshrq_n_s16::<4>(self.0));
            let sum = vmaxq_s16(sum, vdupq_n_s16(0));
            vst1q_s16(samples, vminq_s16(sum, vdupq_n_s16(most.cast_signed())));
        }
    }

    #[inline(always)]
    fn turned(mut lanes: [Self; 8]) -> [Self; 8] {
        // SAFETY: NEON is part of the target.
        let mixed =
            |a: Self, b: Self| unsafe { [Self(vzip1q_s16(a.0, b.0)), Self(vzip2q_s16(a.0, b.0))] };
        // each round takes both halves in turns
        for _ in 0..3 {
            let [a, b, c, d, e, f, g, h] = lanes;
            let [a, b] = [mixed(a, e), mixed(b, f)];
            let [c, d] = [mixed(c, g), mixed(d, h)];
            lanes = [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]];
        }
        lanes
    }
}
