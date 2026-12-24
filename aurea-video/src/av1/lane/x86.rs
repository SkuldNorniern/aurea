//! With SSE2, which every `x86_64` processor has.

use core::arch::x86_64::*;

use super::Lane;

#[derive(Clone, Copy)]
pub(in super::super) struct Short(__m128i);

/// Two factors for each pair of values.
#[inline(always)]
fn factors(by: i32, other: i32) -> __m128i {
    // SAFETY: SSE2 is there, or this module is not.
    unsafe { _mm_set1_epi32(by & 0xFFFF | other << 16) }
}

/// Sums of 4096ths, rounded and put together.
#[inline(always)]
fn joined(low: __m128i, high: __m128i) -> Short {
    // SAFETY: SSE2 is there, or this module is not.
    unsafe {
        let half = _mm_set1_epi32(1 << 11);
        let low = _mm_srai_epi32::<12>(_mm_add_epi32(low, half));
        let high = _mm_srai_epi32::<12>(_mm_add_epi32(high, half));
        Short(_mm_packs_epi32(low, high))
    }
}

/// The sums of both times their factors, the first four and the last.
#[inline(always)]
fn products(a: Short, b: Short, factors: __m128i) -> (__m128i, __m128i) {
    // SAFETY: SSE2 is there, or this module is not.
    unsafe {
        (
            _mm_madd_epi16(_mm_unpacklo_epi16(a.0, b.0), factors),
            _mm_madd_epi16(_mm_unpackhi_epi16(a.0, b.0), factors),
        )
    }
}

impl Lane for Short {
    #[inline(always)]
    fn zero() -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_setzero_si128() })
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        // SAFETY: both halves are 16 bytes to read, at any address.
        unsafe {
            let low = _mm_loadu_si128(values[..4].as_ptr().cast());
            let high = _mm_loadu_si128(values[4..].as_ptr().cast());
            Self(_mm_packs_epi32(low, high))
        }
    }

    #[inline(always)]
    fn sum(self, other: Self, _: i32) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_adds_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn difference(self, other: Self, _: i32) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_subs_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn mix(self, by: i32, other: Self, other_by: i32) -> Self {
        let (low, high) = products(self, other, factors(by, other_by));
        joined(low, high)
    }

    #[inline(always)]
    fn mix_4([a, b, c, d]: [Self; 4], by: [i32; 4]) -> Self {
        let first = products(a, b, factors(by[0], by[1]));
        let second = products(c, d, factors(by[2], by[3]));
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            joined(
                _mm_add_epi32(first.0, second.0),
                _mm_add_epi32(first.1, second.1),
            )
        }
    }

    #[inline(always)]
    fn round(self, shift: u32, _: i32) -> Self {
        let Some(less) = shift.checked_sub(1) else {
            return self;
        };
        // half added before could overflow
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let double = _mm_sra_epi16(self.0, _mm_cvtsi32_si128(less.cast_signed()));
            let odd = _mm_and_si128(double, _mm_set1_epi16(1));
            Self(_mm_add_epi16(_mm_srai_epi16::<1>(double), odd))
        }
    }

    #[inline(always)]
    fn add_to(self, samples: &mut [u16; 8], most: u16) {
        let by = self.round(4, 0);
        // SAFETY: `samples` are 16 bytes to read and write, at any address.
        unsafe {
            let sum = _mm_adds_epi16(_mm_loadu_si128(samples.as_ptr().cast()), by.0);
            let sum = _mm_max_epi16(sum, _mm_setzero_si128());
            let sum = _mm_min_epi16(sum, _mm_set1_epi16(most.cast_signed()));
            _mm_storeu_si128(samples.as_mut_ptr().cast(), sum);
        }
    }

    #[inline(always)]
    fn turned(mut lanes: [Self; 8]) -> [Self; 8] {
        // SAFETY: SSE2 is there, or this module is not.
        let mixed = |a: Self, b: Self| unsafe {
            [
                Self(_mm_unpacklo_epi16(a.0, b.0)),
                Self(_mm_unpackhi_epi16(a.0, b.0)),
            ]
        };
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
