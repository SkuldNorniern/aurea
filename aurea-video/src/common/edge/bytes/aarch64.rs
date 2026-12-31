//! With NEON, which every `aarch64` processor has.

use core::arch::aarch64::*;

use crate::common::edge::Near;
use crate::common::lane::Short;

#[derive(Clone, Copy)]
pub(crate) struct Bytes(uint8x16_t);

impl Bytes {
    /// Eight times the one, and eight times the other.
    #[inline(always)]
    pub(crate) fn pair(first: u8, last: u8) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vcombine_u8(vdup_n_u8(first), vdup_n_u8(last)) })
    }

    /// The samples of both in turns.
    #[inline(always)]
    pub(super) fn of_two(one: [u8; 8], other: [u8; 8]) -> Self {
        // SAFETY: both are 8 bytes to read.
        unsafe {
            let (one, other) = (vld1_u8(one.as_ptr()), vld1_u8(other.as_ptr()));
            Self(vcombine_u8(vzip1_u8(one, other), vzip2_u8(one, other)))
        }
    }

    /// The first eight samples and the last.
    #[inline(always)]
    pub(crate) fn two(self) -> [[u8; 8]; 2] {
        // SAFETY: NEON is part of the target.
        let halves = unsafe { [vget_low_u8(self.0), vget_high_u8(self.0)] };
        halves.map(|half| {
            let mut out = [0; 8];
            // SAFETY: `out` is 8 bytes to write.
            unsafe { vst1_u8(out.as_mut_ptr(), half) };
            out
        })
    }

    /// Eight samples and eight zeros.
    #[inline(always)]
    pub(crate) fn low(samples: &[u8; 8]) -> Self {
        // SAFETY: `samples` are 8 bytes to read.
        Self(unsafe { vcombine_u8(vld1_u8(samples.as_ptr()), vdup_n_u8(0)) })
    }

    #[inline(always)]
    pub(crate) fn load(samples: &[u8; 16]) -> Self {
        // SAFETY: `samples` are 16 bytes to read.
        Self(unsafe { vld1q_u8(samples.as_ptr()) })
    }

    #[inline(always)]
    pub(crate) fn store(self, samples: &mut [u8; 16]) {
        // SAFETY: `samples` are 16 bytes to write.
        unsafe { vst1q_u8(samples.as_mut_ptr(), self.0) }
    }

    /// The samples of both in turns.
    #[inline(always)]
    pub(super) fn mix(self, other: Self) -> [Self; 2] {
        // SAFETY: NEON is part of the target.
        unsafe {
            [
                Self(vzip1q_u8(self.0, other.0)),
                Self(vzip2q_u8(self.0, other.0)),
            ]
        }
    }

    #[inline(always)]
    pub(crate) fn halves(self) -> [Short; 2] {
        // SAFETY: NEON is part of the target.
        let halves = unsafe { [vmovl_u8(vget_low_u8(self.0)), vmovl_high_u8(self.0)] };
        // SAFETY: NEON is part of the target.
        halves.map(|half| Short::from(unsafe { vreinterpretq_s16_u16(half) }))
    }

    #[inline(always)]
    pub(crate) fn of_halves([low, high]: [Short; 2]) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqmovun_high_s16(vqmovun_s16(low.into()), high.into()) })
    }

    /// The means, rounded up.
    #[inline(always)]
    pub(crate) fn mean(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vrhaddq_u8(self.0, other.0) })
    }

    /// The sums, 255 at most.
    #[inline(always)]
    pub(crate) fn plus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqaddq_u8(self.0, other.0) })
    }

    /// The differences, 0 at least.
    #[inline(always)]
    pub(crate) fn less(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqsubq_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub(crate) fn least(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vminq_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub(crate) fn most(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vmaxq_u8(self.0, other.0) })
    }

    /// 1 where one is odd and the other is not.
    #[inline(always)]
    pub(crate) fn odd(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vandq_u8(veorq_u8(self.0, other.0), vdupq_n_u8(1)) })
    }

    /// 255 less the samples.
    #[inline(always)]
    pub(crate) fn inverse(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vmvnq_u8(self.0) })
    }
}

impl Near for Bytes {
    #[inline(always)]
    fn zero() -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vdupq_n_u8(0) })
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vabdq_u8(self.0, other.0) })
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vcgtq_u8(self.0, other.0) })
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vorrq_u8(self.0, other.0) })
    }

    #[inline(always)]
    fn every(self) -> bool {
        // SAFETY: NEON is part of the target.
        unsafe { vminvq_u8(self.0) == u8::MAX }
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vbslq_u8(self.0, yes.0, no.0) })
    }

    #[inline(always)]
    fn far(across: Self, beside: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqaddq_u8(vqaddq_u8(across.0, across.0), vshrq_n_u8::<1>(beside.0)) })
    }

    #[inline(always)]
    fn closer(beside: [Self; 4], uneven: Self, _: u8) -> [Self; 4] {
        // SAFETY: NEON is part of the target.
        unsafe {
            let half = vdupq_n_u8(0x80);
            let [b, a, x, y] = beside.map(|lane| vreinterpretq_s8_u8(veorq_u8(lane.0, half)));
            let uneven = vreinterpretq_s8_u8(uneven.0);
            let outer = vandq_s8(vqsubq_s8(b, y), uneven);
            let by = vqsubq_s8(x, a);
            let by = vqaddq_s8(vqaddq_s8(vqaddq_s8(outer, by), by), by);
            let after = vshrq_n_s8::<3>(vqaddq_s8(by, vdupq_n_s8(4)));
            let before = vshrq_n_s8::<3>(vqaddq_s8(by, vdupq_n_s8(3)));
            let more = vbicq_s8(vrshrq_n_s8::<1>(after), uneven);
            [
                vqaddq_s8(b, more),
                vqaddq_s8(a, before),
                vqsubq_s8(x, after),
                vqsubq_s8(y, more),
            ]
            .map(|lane| Self(veorq_u8(vreinterpretq_u8_s8(lane), half)))
        }
    }

    #[inline(always)]
    fn smooth<const N: usize, const R: usize, const SHIFT: i32>(near: &[Self; N]) -> [Self; N] {
        super::smooth_halves::<_, N, R, SHIFT>(near, Self::halves, Self::of_halves)
    }
}
