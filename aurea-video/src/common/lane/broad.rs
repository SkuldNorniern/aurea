//! Sixteen values in a register of AVX2: two lanes of eight beside each other.

use core::arch::x86_64::*;

use super::Total;
use crate::common::avx2::Here;

/// Made only where AVX2 is there, so all that is done with them may use it.
#[derive(Clone, Copy)]
pub(crate) struct Broad(__m256i);

impl Broad {
    #[inline(always)]
    pub(crate) fn zero(_: Here) -> Self {
        // SAFETY: AVX2 is there.
        Self(unsafe { _mm256_setzero_si256() })
    }

    #[inline(always)]
    pub(crate) fn load(_: Here, values: &[u16; 16]) -> Self {
        // SAFETY: AVX2 is there, and `values` has 32 bytes.
        Self(unsafe { _mm256_loadu_si256(values.as_ptr().cast()) })
    }

    #[inline(always)]
    pub(crate) fn store(self, values: &mut [u16; 16]) {
        // SAFETY: AVX2 is there, and `values` has 32 bytes.
        unsafe { _mm256_storeu_si256(values.as_mut_ptr().cast(), self.0) }
    }

    /// Rows become columns.
    #[inline(always)]
    pub(crate) fn turned(rows: &[Self; 16]) -> [Self; 16] {
        let mut out = *rows;
        for (half, rows) in rows.as_chunks::<8>().0.iter().enumerate() {
            for (out, row) in out[8 * half..].iter_mut().zip(Self::turned_8(rows)) {
                *out = row;
            }
        }
        let (first, last) = out.split_at_mut(8);
        for (first, last) in first.iter_mut().zip(last) {
            // SAFETY: AVX2 is there.
            unsafe {
                let left = _mm256_permute2x128_si256::<0x20>(first.0, last.0);
                last.0 = _mm256_permute2x128_si256::<0x31>(first.0, last.0);
                first.0 = left;
            }
        }
        out
    }

    /// The same for both halves of eight rows, each alone.
    #[inline(always)]
    fn turned_8(rows: &[Self; 8]) -> [Self; 8] {
        let [a, b, c, d, e, f, g, h] = rows.map(|row| row.0);
        // SAFETY: AVX2 is there.
        unsafe {
            let (a, b, c, d, e, f, g, h) = (
                _mm256_unpacklo_epi16(a, b),
                _mm256_unpackhi_epi16(a, b),
                _mm256_unpacklo_epi16(c, d),
                _mm256_unpackhi_epi16(c, d),
                _mm256_unpacklo_epi16(e, f),
                _mm256_unpackhi_epi16(e, f),
                _mm256_unpacklo_epi16(g, h),
                _mm256_unpackhi_epi16(g, h),
            );
            let (a, b, c, d, e, f, g, h) = (
                _mm256_unpacklo_epi32(a, c),
                _mm256_unpackhi_epi32(a, c),
                _mm256_unpacklo_epi32(b, d),
                _mm256_unpackhi_epi32(b, d),
                _mm256_unpacklo_epi32(e, g),
                _mm256_unpackhi_epi32(e, g),
                _mm256_unpacklo_epi32(f, h),
                _mm256_unpackhi_epi32(f, h),
            );
            [
                Self(_mm256_unpacklo_epi64(a, e)),
                Self(_mm256_unpackhi_epi64(a, e)),
                Self(_mm256_unpacklo_epi64(b, f)),
                Self(_mm256_unpackhi_epi64(b, f)),
                Self(_mm256_unpacklo_epi64(c, g)),
                Self(_mm256_unpackhi_epi64(c, g)),
                Self(_mm256_unpacklo_epi64(d, h)),
                Self(_mm256_unpackhi_epi64(d, h)),
            ]
        }
    }
}

/// Sixteen sums of 32 bits.
#[derive(Clone, Copy)]
pub(crate) struct BroadSums(__m256i, __m256i);

impl Total for BroadSums {
    type Lane = Broad;

    #[inline(always)]
    fn of([a, b]: [Broad; 2], by: [i16; 2]) -> Self {
        let by = i32::from(by[0]) & 0xFFFF | i32::from(by[1]) << 16;
        // SAFETY: AVX2 is there.
        unsafe {
            let by = _mm256_set1_epi32(by);
            Self(
                _mm256_madd_epi16(_mm256_unpacklo_epi16(a.0, b.0), by),
                _mm256_madd_epi16(_mm256_unpackhi_epi16(a.0, b.0), by),
            )
        }
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        // SAFETY: AVX2 is there.
        unsafe {
            Self(
                _mm256_add_epi32(self.0, other.0),
                _mm256_add_epi32(self.1, other.1),
            )
        }
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        // SAFETY: AVX2 is there.
        unsafe {
            Self(
                _mm256_sub_epi32(self.0, other.0),
                _mm256_sub_epi32(self.1, other.1),
            )
        }
    }

    #[inline(always)]
    fn more(self, by: i32) -> Self {
        // SAFETY: AVX2 is there.
        let by = unsafe { _mm256_set1_epi32(by) };
        self.plus(Self(by, by))
    }

    #[inline(always)]
    fn right(self, shift: u32) -> Broad {
        // SAFETY: AVX2 is there.
        unsafe {
            let shift = _mm_cvtsi32_si128(shift as i32);
            Broad(_mm256_packs_epi32(
                _mm256_sra_epi32(self.0, shift),
                _mm256_sra_epi32(self.1, shift),
            ))
        }
    }
}
