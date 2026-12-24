//! With NEON, which every `aarch64` processor has.

use core::arch::aarch64::*;

use super::{Found, Lane, Samples};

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

/// Sums without the lowest `N` bits, rounded and put together.
#[inline(always)]
fn joined<const N: i32>(low: int32x4_t, high: int32x4_t) -> Short {
    // SAFETY: NEON is part of the target.
    unsafe {
        Short(vcombine_s16(
            vqrshrn_n_s32::<N>(low),
            vqrshrn_n_s32::<N>(high),
        ))
    }
}

#[inline(always)]
fn products_4([a, b, c, d]: [Short; 4], by: [i32; 4]) -> (int32x4_t, int32x4_t) {
    let first = products(a, by[0], b, by[1]);
    let second = products(c, by[2], d, by[3]);
    // SAFETY: NEON is part of the target.
    unsafe { (vaddq_s32(first.0, second.0), vaddq_s32(first.1, second.1)) }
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
        joined::<12>(low, high)
    }

    #[inline(always)]
    fn mix_4(lanes: [Self; 4], by: [i32; 4]) -> Self {
        let (low, high) = products_4(lanes, by);
        joined::<12>(low, high)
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

impl Samples for Short {
    #[inline(always)]
    fn load(samples: &[u16; 8]) -> Self {
        // SAFETY: `samples` are 16 bytes to read.
        Self(unsafe { vreinterpretq_s16_u16(vld1q_u16(samples.as_ptr())) })
    }

    #[inline(always)]
    fn store(self, samples: &mut [u16; 8]) {
        // SAFETY: `samples` are 16 bytes to write.
        unsafe { vst1q_u16(samples.as_mut_ptr(), vreinterpretq_u16_s16(self.0)) }
    }

    #[inline(always)]
    fn all(value: i16) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vdupq_n_s16(value) })
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vsubq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vabdq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vreinterpretq_s16_u16(vcgtq_s16(self.0, other.0)) })
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vorrq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn every(self) -> bool {
        // SAFETY: NEON is part of the target.
        unsafe { vminvq_u16(vreinterpretq_u16_s16(self.0)) == u16::MAX }
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vbslq_s16(vreinterpretq_u16_s16(self.0), yes.0, no.0) })
    }

    #[inline(always)]
    fn right<const N: i32>(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vshrq_n_s16::<N>(self.0) })
    }

    #[inline(always)]
    fn part<const N: i32>(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vreinterpretq_s16_u16(vshrq_n_u16::<N>(vreinterpretq_u16_s16(self.0))) })
    }

    #[inline(always)]
    fn within(self, least: Self, most: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vminq_s16(vmaxq_s16(self.0, least.0), most.0) })
    }

    #[inline(always)]
    fn weigh(lanes: [Self; 4], by: [i16; 4]) -> Self {
        let (low, high) = products_4(lanes, by.map(i32::from));
        joined::<16>(low, high)
    }

    #[inline(always)]
    fn rgba(colors: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        // SAFETY: `pixels` are 32 bytes to write.
        unsafe {
            let [red, green, blue] = colors.map(|color| vqmovun_s16(color.0));
            vst4_u8(
                pixels.as_mut_ptr().cast(),
                uint8x8x4_t(red, green, blue, vdup_n_u8(255)),
            );
        }
    }
}

/// Finds which of four values with the statistics `cdf` is at `value` of the range.
#[inline(always)]
pub(in super::super) fn four(cdf: &mut [u16; 5], range: u32, value: u32, adapts: bool) -> Found {
    const LAST: [u16; 4] = [12, 8, 4, 0];
    let mut bounds = [0; 5];
    bounds[0] = range as u16;
    let seen = cdf[4];
    // SAFETY: NEON is part of the target. The first four of `cdf` are read and written, and the four
    // of `bounds` from the second one on.
    let symbol = unsafe {
        let chances = vld1_u16(cdf.as_ptr());
        // where the part of each value starts, 0 for the last one
        let above = vshr_n_u16::<6>(vsub_u16(vdup_n_u16(1 << 15), chances));
        let starts = vshrn_n_u32::<1>(vmull_n_u16(above, (range >> 8) as u16));
        let starts = vadd_u16(starts, vld1_u16(LAST.as_ptr()));
        vst1_u16(bounds.as_mut_ptr().add(1), starts);
        // the values that start at `value` or before it: from the right one on
        let before = vcle_u16(starts, vdup_n_u16(value as u16));
        if adapts {
            let speed = 5 + i16::from(seen > 15) + i16::from(seen > 31);
            let top = vdup_n_u16(0x8001 - (1 << speed));
            let far = vreinterpret_s16_u16(vsub_u16(chances, vand_u16(before, top)));
            let step = vreinterpret_u16_s16(vshl_s16(far, vdup_n_s16(-speed)));
            vst1_u16(cdf.as_mut_ptr(), vsub_u16(chances, step));
        }
        vget_lane_u64::<0>(vreinterpret_u64_u16(before)).trailing_zeros() as usize / 16
    };
    if adapts {
        cdf[4] = seen + u16::from(seen < 32);
    }
    let symbol = symbol & 3;
    Found {
        symbol,
        low: bounds[symbol + 1].into(),
        high: bounds[symbol].into(),
    }
}
