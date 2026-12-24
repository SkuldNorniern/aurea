//! With SSE2, which every `x86_64` processor has.

use core::arch::x86_64::*;

#[derive(Clone, Copy)]
pub(in super::super) struct Lane(__m128i);

impl Lane {
    #[inline(always)]
    pub(in super::super) fn load(values: &[i16; 8]) -> Self {
        // SAFETY: `values` are 16 bytes to read, at any address.
        Self(unsafe { _mm_loadu_si128(values.as_ptr().cast()) })
    }

    #[inline(always)]
    pub(in super::super) fn all(value: i16) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_set1_epi16(value) })
    }

    /// The largest or smallest value for sums that do not fit.
    #[inline(always)]
    pub(in super::super) fn sum(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_adds_epi16(self.0, other.0) })
    }

    #[inline(always)]
    pub(in super::super) fn difference(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_subs_epi16(self.0, other.0) })
    }

    /// [`sum`](Self::sum) of what fits.
    #[inline(always)]
    pub(in super::super) fn plus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_add_epi16(self.0, other.0) })
    }

    #[inline(always)]
    pub(in super::super) fn minus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_sub_epi16(self.0, other.0) })
    }

    /// `factor` 65536ths, rounded down.
    #[inline(always)]
    pub(in super::super) fn part(self, factor: i16) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_mulhi_epi16(self.0, _mm_set1_epi16(factor)) })
    }

    #[inline(always)]
    pub(in super::super) fn times_4(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_slli_epi16::<2>(self.0) })
    }

    /// Rounded down.
    #[inline(always)]
    pub(in super::super) fn sixteenth(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_srai_epi16::<4>(self.0) })
    }

    #[inline(always)]
    pub(in super::super) fn store(self, values: &mut [i16; 8]) {
        // SAFETY: `values` are 16 bytes to write, at any address.
        unsafe { _mm_storeu_si128(values.as_mut_ptr().cast(), self.0) }
    }

    /// One of each in turns.
    #[inline(always)]
    pub(in super::super) fn pairs(a: Self, b: Self) -> [Self; 2] {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            [
                Self(_mm_unpacklo_epi16(a.0, b.0)),
                Self(_mm_unpackhi_epi16(a.0, b.0)),
            ]
        }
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
        // SAFETY: `out` are 8 bytes to write, at any address.
        unsafe { _mm_storel_epi64(out.as_mut_ptr().cast(), _mm_packus_epi16(self.0, self.0)) }
    }

    /// Pixels of red, green and blue.
    #[inline(always)]
    pub(in super::super) fn rgba([red, green, blue]: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        let (low, high) = pixels.split_at_mut(4);
        // SAFETY: both halves are 16 bytes to write, at any address.
        unsafe {
            let first = _mm_packus_epi16(red.0, blue.0);
            let second = _mm_packus_epi16(green.0, _mm_set1_epi16(255));
            let red_green = _mm_unpacklo_epi8(first, second);
            let blue_alpha = _mm_unpackhi_epi8(first, second);
            let pixels = _mm_unpacklo_epi16(red_green, blue_alpha);
            _mm_storeu_si128(low.as_mut_ptr().cast(), pixels);
            let pixels = _mm_unpackhi_epi16(red_green, blue_alpha);
            _mm_storeu_si128(high.as_mut_ptr().cast(), pixels);
        }
    }
}
