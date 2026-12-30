//! With SSE2, which every `x86_64` processor has.

use core::arch::x86_64::*;

use crate::common::edge::Near;
use crate::common::lane::Short;

#[derive(Clone, Copy)]
pub(crate) struct Bytes(__m128i);

impl Bytes {
    /// Eight times the one, and eight times the other.
    #[inline(always)]
    pub(crate) fn pair(first: u8, last: u8) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let first = _mm_set1_epi8(first.cast_signed());
            let last = _mm_set1_epi8(last.cast_signed());
            Self(_mm_unpacklo_epi64(first, last))
        }
    }

    /// The samples of both in turns.
    #[inline(always)]
    pub(super) fn of_two(one: [u8; 8], other: [u8; 8]) -> Self {
        let [one, other] = [one, other].map(i64::from_le_bytes);
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            Self(_mm_unpacklo_epi8(
                _mm_cvtsi64_si128(one),
                _mm_cvtsi64_si128(other),
            ))
        }
    }

    /// The first eight samples and the last.
    #[inline(always)]
    pub(crate) fn two(self) -> [[u8; 8]; 2] {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let last = _mm_unpackhi_epi64(self.0, self.0);
            [_mm_cvtsi128_si64(self.0), _mm_cvtsi128_si64(last)].map(i64::to_le_bytes)
        }
    }

    /// Eight samples and eight zeros.
    #[inline(always)]
    pub(crate) fn low(samples: &[u8; 8]) -> Self {
        // SAFETY: `samples` are 8 bytes to read, at any address.
        Self(unsafe { _mm_loadl_epi64(samples.as_ptr().cast()) })
    }

    #[inline(always)]
    pub(crate) fn load(samples: &[u8; 16]) -> Self {
        // SAFETY: `samples` are 16 bytes to read, at any address.
        Self(unsafe { _mm_loadu_si128(samples.as_ptr().cast()) })
    }

    #[inline(always)]
    pub(crate) fn store(self, samples: &mut [u8; 16]) {
        // SAFETY: `samples` are 16 bytes to write, at any address.
        unsafe { _mm_storeu_si128(samples.as_mut_ptr().cast(), self.0) }
    }

    /// The samples of both in turns.
    #[inline(always)]
    pub(super) fn mix(self, other: Self) -> [Self; 2] {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            [
                Self(_mm_unpacklo_epi8(self.0, other.0)),
                Self(_mm_unpackhi_epi8(self.0, other.0)),
            ]
        }
    }

    #[inline(always)]
    pub(super) fn halves(self) -> [Short; 2] {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let zero = _mm_setzero_si128();
            [
                Short::from(_mm_unpacklo_epi8(self.0, zero)),
                Short::from(_mm_unpackhi_epi8(self.0, zero)),
            ]
        }
    }

    #[inline(always)]
    pub(super) fn of_halves([low, high]: [Short; 2]) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_packus_epi16(low.into(), high.into()) })
    }

    /// The means, rounded up.
    #[inline(always)]
    pub(crate) fn mean(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_avg_epu8(self.0, other.0) })
    }

    /// The sums, 255 at most.
    #[inline(always)]
    pub(crate) fn plus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_adds_epu8(self.0, other.0) })
    }

    /// The differences, 0 at least.
    #[inline(always)]
    pub(crate) fn less(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_subs_epu8(self.0, other.0) })
    }

    #[inline(always)]
    pub(crate) fn least(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_min_epu8(self.0, other.0) })
    }

    #[inline(always)]
    pub(crate) fn most(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_max_epu8(self.0, other.0) })
    }

    /// 1 where one is odd and the other is not.
    #[inline(always)]
    pub(crate) fn odd(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_and_si128(_mm_xor_si128(self.0, other.0), _mm_set1_epi8(1)) })
    }

    /// 255 less the samples.
    #[inline(always)]
    pub(crate) fn inverse(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_xor_si128(self.0, _mm_set1_epi8(-1)) })
    }
}

impl Near for Bytes {
    #[inline(always)]
    fn zero() -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_setzero_si128() })
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let (one, other) = (self.0, other.0);
            Self(_mm_or_si128(
                _mm_subs_epu8(one, other),
                _mm_subs_epu8(other, one),
            ))
        }
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let is_not = _mm_cmpeq_epi8(_mm_subs_epu8(self.0, other.0), _mm_setzero_si128());
            Self(_mm_xor_si128(is_not, _mm_set1_epi8(-1)))
        }
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_or_si128(self.0, other.0) })
    }

    #[inline(always)]
    fn every(self) -> bool {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe { _mm_movemask_epi8(self.0) == 0xFFFF }
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let (yes, no) = (_mm_and_si128(self.0, yes.0), _mm_andnot_si128(self.0, no.0));
            Self(_mm_or_si128(yes, no))
        }
    }

    #[inline(always)]
    fn far(across: Self, beside: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let half = _mm_and_si128(_mm_srli_epi16::<1>(beside.0), _mm_set1_epi8(0x7F));
            Self(_mm_adds_epu8(_mm_adds_epu8(across.0, across.0), half))
        }
    }

    #[inline(always)]
    fn closer(beside: [Self; 4], uneven: Self, _: u8) -> [Self; 4] {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let half = _mm_set1_epi8(-128);
            let [b, a, x, y] = beside.map(|lane| _mm_xor_si128(lane.0, half));
            // without the lowest three bits, rounded down
            let eighth = |value: __m128i| {
                let value = _mm_srli_epi16::<3>(_mm_xor_si128(value, half));
                let value = _mm_and_si128(value, _mm_set1_epi8(0x1F));
                _mm_sub_epi8(value, _mm_set1_epi8(16))
            };
            let outer = _mm_and_si128(_mm_subs_epi8(b, y), uneven.0);
            let by = _mm_subs_epi8(x, a);
            let by = _mm_adds_epi8(_mm_adds_epi8(_mm_adds_epi8(outer, by), by), by);
            let after = eighth(_mm_adds_epi8(by, _mm_set1_epi8(4)));
            let before = eighth(_mm_adds_epi8(by, _mm_set1_epi8(3)));
            let more = _mm_sub_epi8(_mm_avg_epu8(_mm_xor_si128(after, half), half), half);
            let more = _mm_andnot_si128(uneven.0, more);
            [
                _mm_adds_epi8(b, more),
                _mm_adds_epi8(a, before),
                _mm_subs_epi8(x, after),
                _mm_subs_epi8(y, more),
            ]
            .map(|lane| Self(_mm_xor_si128(lane, half)))
        }
    }

    #[inline(always)]
    fn smooth<const N: usize, const R: usize, const SHIFT: i32>(near: &[Self; N]) -> [Self; N] {
        super::smooth_halves::<_, N, R, SHIFT>(near, Self::halves, Self::of_halves)
    }
}
