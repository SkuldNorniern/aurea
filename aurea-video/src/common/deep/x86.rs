//! With AVX2, on processors that have it.

use core::arch::x86_64::*;

use super::{BITS, Cut, Rows, STRIDE};
use crate::common::weigh::Lines;

/// The rows of `lines` with all that is read of them, and those of `out`.
#[inline(always)]
fn rows<'a, T, const N: usize>(
    lines: Lines<'a, T>,
    out: Rows<'a>,
) -> impl Iterator<Item = (&'a [T], &'a mut [u16])> {
    let Rows {
        values,
        stride,
        width,
        height,
    } = out;
    let width = width.next_multiple_of(8);
    let values = values.chunks_mut(stride).take(height);
    values.enumerate().map(move |(row, out)| {
        let line = &lines.samples[row * lines.stride..];
        (&line[..(N - 1) * lines.step + width], &mut out[..width])
    })
}

/// See [`raise_bytes`](super::raise_bytes).
#[target_feature(enable = "avx2")]
pub(super) fn raise_bytes<const N: usize>(lines: Lines<'_, u8>, by: [i16; N], out: Rows<'_>) {
    sum_bytes::<N, false>(lines, by, (1, 0), out);
}

/// See [`round_bytes`](super::round_bytes).
#[target_feature(enable = "avx2")]
pub(super) fn round_bytes<const N: usize>(
    lines: Lines<'_, u8>,
    by: [i16; N],
    cut: (u32, i16),
    out: Rows<'_>,
) {
    sum_bytes::<N, true>(lines, by, cut, out);
}

/// Sums that are `ROUNDED` by `shift` bits and less a `bias`, or have all bits.
#[target_feature(enable = "avx2")]
#[inline]
fn sum_bytes<const N: usize, const ROUNDED: bool>(
    lines: Lines<'_, u8>,
    by: [i16; N],
    (shift, bias): (u32, i16),
    out: Rows<'_>,
) {
    let step = lines.step;
    let (half, bias) = (_mm256_set1_epi16(1 << (shift - 1)), _mm256_set1_epi16(bias));
    let shift = _mm_cvtsi32_si128(shift.cast_signed());
    let mut pairs = [_mm256_setzero_si256(); 4];
    for (pair, by) in pairs.iter_mut().zip(by.as_chunks::<2>().0) {
        *pair = _mm256_set1_epi16(by[0] & 0xFF | by[1] << 8);
    }
    for (line, out) in rows::<_, N>(lines, out) {
        let mut at = 0;
        let (wide, rest) = out.as_chunks_mut::<16>();
        for out in wide {
            let mut sum = _mm256_setzero_si256();
            for (tap, pair) in pairs[..N / 2].iter().enumerate() {
                // SAFETY: there are 16 bytes from `at` on in each of the `N` rows.
                let [one, other] = [2 * tap, 2 * tap + 1].map(|tap| unsafe {
                    _mm_loadu_si128(line.as_ptr().add(at + tap * step).cast())
                });
                let low = _mm256_castsi128_si256(_mm_unpacklo_epi8(one, other));
                let both = _mm256_inserti128_si256::<1>(low, _mm_unpackhi_epi8(one, other));
                sum = _mm256_add_epi16(sum, _mm256_maddubs_epi16(both, *pair));
            }
            if ROUNDED {
                sum = _mm256_sra_epi16(_mm256_add_epi16(sum, half), shift);
                sum = _mm256_sub_epi16(sum, bias);
            }
            // SAFETY: `out` has 32 bytes.
            unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), sum) };
            at += 16;
        }
        for out in rest.as_chunks_mut::<8>().0 {
            let mut sum = _mm_setzero_si128();
            for (tap, pair) in pairs[..N / 2].iter().enumerate() {
                // SAFETY: there are 8 bytes from `at` on in each of the `N` rows.
                let [one, other] = [2 * tap, 2 * tap + 1].map(|tap| unsafe {
                    _mm_loadl_epi64(line.as_ptr().add(at + tap * step).cast())
                });
                let both = _mm_unpacklo_epi8(one, other);
                sum = _mm_add_epi16(sum, _mm_maddubs_epi16(both, _mm256_castsi256_si128(*pair)));
            }
            if ROUNDED {
                let (half, bias) = (_mm256_castsi256_si128(half), _mm256_castsi256_si128(bias));
                sum = _mm_sub_epi16(_mm_sra_epi16(_mm_add_epi16(sum, half), shift), bias);
            }
            // SAFETY: `out` has 16 bytes.
            unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), sum) };
            at += 8;
        }
    }
}

/// See [`raise`](super::raise).
#[target_feature(enable = "avx2")]
pub(super) fn raise<const N: usize>(lines: Lines<'_, u16>, by: [i16; N], cut: Cut, out: Rows<'_>) {
    let step = lines.step;
    let more = _mm256_set1_epi32(cut.more);
    let shift = _mm_cvtsi32_si128(cut.shift.cast_signed());
    let mut pairs = [_mm256_setzero_si256(); 4];
    for (pair, by) in pairs.iter_mut().zip(by.as_chunks::<2>().0) {
        *pair = _mm256_set1_epi32(i32::from(by[0]) & 0xFFFF | i32::from(by[1]) << 16);
    }
    for (line, out) in rows::<_, N>(lines, out) {
        let mut at = 0;
        let (wide, rest) = out.as_chunks_mut::<16>();
        for out in wide {
            let mut sums = [more; 2];
            for (tap, pair) in pairs[..N / 2].iter().enumerate() {
                // SAFETY: there are 16 values from `at` on in each of the `N` rows.
                let [one, other] = [2 * tap, 2 * tap + 1].map(|tap| unsafe {
                    _mm256_loadu_si256(line.as_ptr().add(at + tap * step).cast())
                });
                let low = _mm256_madd_epi16(_mm256_unpacklo_epi16(one, other), *pair);
                let high = _mm256_madd_epi16(_mm256_unpackhi_epi16(one, other), *pair);
                sums = [
                    _mm256_add_epi32(sums[0], low),
                    _mm256_add_epi32(sums[1], high),
                ];
            }
            let [low, high] = [
                _mm256_sra_epi32(sums[0], shift),
                _mm256_sra_epi32(sums[1], shift),
            ];
            // SAFETY: `out` has 32 bytes.
            unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), _mm256_packs_epi32(low, high)) };
            at += 16;
        }
        for out in rest.as_chunks_mut::<8>().0 {
            let mut sum = more;
            for (tap, pair) in pairs[..N / 2].iter().enumerate() {
                // SAFETY: there are 8 values from `at` on in each of the `N` rows.
                let [one, other] = [2 * tap, 2 * tap + 1].map(|tap| unsafe {
                    _mm_loadu_si128(line.as_ptr().add(at + tap * step).cast())
                });
                let low = _mm256_castsi128_si256(_mm_unpacklo_epi16(one, other));
                let both = _mm256_inserti128_si256::<1>(low, _mm_unpackhi_epi16(one, other));
                sum = _mm256_add_epi32(sum, _mm256_madd_epi16(both, *pair));
            }
            let sum = _mm256_sra_epi32(sum, shift);
            let (low, high) = (
                _mm256_castsi256_si128(sum),
                _mm256_extracti128_si256::<1>(sum),
            );
            // SAFETY: `out` has 16 bytes.
            unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), _mm_packs_epi32(low, high)) };
            at += 8;
        }
    }
}

/// The rounded means of 16 values.
#[target_feature(enable = "avx2")]
#[inline]
fn mean_16(one: &[u16; 16], other: &[u16; 16], depth: u8) -> __m256i {
    // SAFETY: both have 32 bytes.
    let [one, other] =
        [one, other].map(|values| unsafe { _mm256_loadu_si256(values.as_ptr().cast()) });
    let shift = i32::from(BITS + 1 - depth);
    let half = _mm256_set1_epi16(1 << (shift - 1));
    let sum = _mm256_adds_epi16(_mm256_adds_epi16(one, other), half);
    _mm256_sra_epi16(sum, _mm_cvtsi32_si128(shift))
}

/// Stores as many bytes as `out` has, 16 at most and an even count.
#[target_feature(enable = "avx2")]
#[inline]
fn store(mut bytes: __m128i, mut out: &mut [u8]) {
    if let Some(out) = out.first_chunk_mut::<16>() {
        // SAFETY: `out` has 16 bytes.
        unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), bytes) };
        return;
    }
    if out.len() >= 8 {
        let (first, rest) = out.split_at_mut(8);
        first.copy_from_slice(&_mm_cvtsi128_si64(bytes).to_le_bytes());
        bytes = _mm_srli_si128::<8>(bytes);
        out = rest;
    }
    let rest = _mm_cvtsi128_si64(bytes).to_le_bytes();
    for (out, two) in out
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(rest.as_chunks().0)
    {
        *out = *two;
    }
}

/// See [`mean_bytes`](super::mean_bytes).
#[target_feature(enable = "avx2")]
pub(super) fn mean_bytes<'a>([one, other]: [&[u16]; 2], out: impl Iterator<Item = &'a mut [u8]>) {
    let rows = one
        .as_chunks::<STRIDE>()
        .0
        .iter()
        .zip(other.as_chunks::<STRIDE>().0);
    for ((one, other), out) in rows.zip(out) {
        let both = one.as_chunks().0.iter().zip(other.as_chunks().0);
        for ((one, other), out) in both.zip(out.chunks_mut(16)) {
            let mean = mean_16(one, other, 8);
            let (low, high) = (
                _mm256_castsi256_si128(mean),
                _mm256_extracti128_si256::<1>(mean),
            );
            store(_mm_packus_epi16(low, high), out);
        }
    }
}

/// See [`mean`](super::mean).
#[target_feature(enable = "avx2")]
pub(super) fn mean<'a>(
    [one, other]: [&[u16]; 2],
    depth: u8,
    out: impl Iterator<Item = &'a mut [u16]>,
) {
    let most = _mm256_set1_epi16((1 << depth) - 1);
    let rows = one
        .as_chunks::<STRIDE>()
        .0
        .iter()
        .zip(other.as_chunks::<STRIDE>().0);
    for ((one, other), out) in rows.zip(out) {
        let both = one.as_chunks().0.iter().zip(other.as_chunks().0);
        for ((one, other), out) in both.zip(out.chunks_mut(16)) {
            let mean = _mm256_max_epi16(mean_16(one, other, depth), _mm256_setzero_si256());
            let mean = _mm256_min_epi16(mean, most);
            let (low, high) = (
                _mm256_castsi256_si128(mean),
                _mm256_extracti128_si256::<1>(mean),
            );
            for (eight, out) in [low, high].into_iter().zip(out.chunks_mut(8)) {
                store_8(eight, out);
            }
        }
    }
}

/// The same for up to 8 values of 16 bits.
#[target_feature(enable = "avx2")]
#[inline]
fn store_8(values: __m128i, out: &mut [u16]) {
    let mut whole = [0; 8];
    let is_whole = out.len() == 8;
    let to = if is_whole { &mut *out } else { &mut whole };
    // SAFETY: both have 16 bytes.
    unsafe { _mm_storeu_si128(to.as_mut_ptr().cast(), values) };
    if !is_whole {
        for (out, value) in out.iter_mut().zip(whole) {
            *out = value;
        }
    }
}
