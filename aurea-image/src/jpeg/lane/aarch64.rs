//! With NEON, which every `aarch64` processor has.

use core::arch::aarch64::*;

#[derive(Clone, Copy)]
pub(in super::super) struct Lane(int16x8_t);

impl Lane {
    #[inline(always)]
    pub(in super::super) fn load(values: &[i16; 8]) -> Self {
        // SAFETY: `values` are 16 bytes to read.
        Self(unsafe { vld1q_s16(values.as_ptr()) })
    }

    #[inline(always)]
    pub(in super::super) fn all(value: i16) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vdupq_n_s16(value) })
    }

    /// The largest or smallest value for sums that do not fit.
    #[inline(always)]
    pub(in super::super) fn sum(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    pub(in super::super) fn difference(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqsubq_s16(self.0, other.0) })
    }

    /// [`sum`](Self::sum) of what fits.
    #[inline(always)]
    pub(in super::super) fn plus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    pub(in super::super) fn minus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vsubq_s16(self.0, other.0) })
    }

    /// `factor` 65536ths, rounded down.
    #[inline(always)]
    pub(in super::super) fn part(self, factor: i16) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe {
            let low = vmull_n_s16(vget_low_s16(self.0), factor);
            let high = vmull_n_s16(vget_high_s16(self.0), factor);
            vcombine_s16(vshrn_n_s32::<16>(low), vshrn_n_s32::<16>(high))
        })
    }

    #[inline(always)]
    pub(in super::super) fn times_4(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vshlq_n_s16::<2>(self.0) })
    }

    /// Rounded down.
    #[inline(always)]
    pub(in super::super) fn sixteenth(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vshrq_n_s16::<4>(self.0) })
    }

    #[inline(always)]
    pub(in super::super) fn store(self, values: &mut [i16; 8]) {
        // SAFETY: `values` are 16 bytes to write.
        unsafe { vst1q_s16(values.as_mut_ptr(), self.0) }
    }

    /// One of each in turns.
    #[inline(always)]
    pub(in super::super) fn pairs(a: Self, b: Self) -> [Self; 2] {
        // SAFETY: NEON is part of the target.
        unsafe { [Self(vzip1q_s16(a.0, b.0)), Self(vzip2q_s16(a.0, b.0))] }
    }

    /// Rows become columns: each round takes both halves in turns.
    #[inline(always)]
    pub(in super::super) fn turned(mut lanes: [Self; 8]) -> [Self; 8] {
        for _ in 0..3 {
            let [a, b, c, d, e, f, g, h] = lanes;
            let [a, b, c, d] = [
                Self::pairs(a, e),
                Self::pairs(b, f),
                Self::pairs(c, g),
                Self::pairs(d, h),
            ];
            lanes = [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]];
        }
        lanes
    }

    /// From 0 to 255.
    #[inline(always)]
    pub(in super::super) fn bytes(self, out: &mut [u8; 8]) {
        // SAFETY: `out` are 8 bytes to write.
        unsafe { vst1_u8(out.as_mut_ptr(), vqmovun_s16(self.0)) }
    }

    /// Pixels of red, green and blue.
    #[inline(always)]
    pub(in super::super) fn rgba(colors: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        // SAFETY: `pixels` are 32 bytes to write.
        unsafe {
            let [red, green, blue] = colors.map(|color| vqmovun_s16(color.0));
            let pixel = uint8x8x4_t(red, green, blue, vdup_n_u8(255));
            vst4_u8(pixels.as_mut_ptr().cast(), pixel);
        }
    }
}
