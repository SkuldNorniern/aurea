//! With AVX2, on processors that have it.

use core::arch::x86_64::*;

/// Adds one of `values` to each byte, by how many of its neighbors are above or below it. There are
/// 7 more bytes than `out` has in the others.
#[target_feature(enable = "avx2")]
pub(super) fn edges(out: &mut [u8], [before, own, after]: [&[u8]; 3], values: [i16; 4]) {
    let len = out.len().next_multiple_of(8);
    let near = [before, own, after].map(|line| &line[..len]);
    let [low, less, more, high] = values.map(|value| value as i8);
    // from two below to two above
    let by = _mm_setr_epi8(low, less, 0, more, high, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
    let mut at = 0;
    let (wide, rest) = out.as_chunks_mut::<32>();
    for out in wide {
        let by = _mm256_broadcastsi128_si256(by);
        let top = _mm256_set1_epi8(-128);
        // SAFETY: each line has 32 bytes from `at` on.
        let [before, own, after] =
            near.map(|line| unsafe { _mm256_loadu_si256(line.as_ptr().add(at).cast()) });
        // 1 where it is above the other, -1 where it is below
        let sign = |other: __m256i| {
            _mm256_sub_epi8(
                _mm256_cmpeq_epi8(_mm256_min_epu8(own, other), own),
                _mm256_cmpeq_epi8(_mm256_max_epu8(own, other), own),
            )
        };
        let sum = _mm256_add_epi8(sign(before), sign(after));
        let by = _mm256_shuffle_epi8(by, _mm256_add_epi8(sum, _mm256_set1_epi8(2)));
        let done = _mm256_adds_epi8(_mm256_xor_si256(own, top), by);
        // SAFETY: `out` has 32 bytes.
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), _mm256_xor_si256(done, top)) };
        at += 32;
    }
    for out in rest.chunks_mut(8) {
        let top = _mm_set1_epi8(-128);
        // SAFETY: each line has 8 bytes from `at` on.
        let [before, own, after] =
            near.map(|line| unsafe { _mm_loadl_epi64(line.as_ptr().add(at).cast()) });
        let sign = |other: __m128i| {
            _mm_sub_epi8(
                _mm_cmpeq_epi8(_mm_min_epu8(own, other), own),
                _mm_cmpeq_epi8(_mm_max_epu8(own, other), own),
            )
        };
        let sum = _mm_add_epi8(sign(before), sign(after));
        let by = _mm_shuffle_epi8(by, _mm_add_epi8(sum, _mm_set1_epi8(2)));
        let done = _mm_xor_si128(_mm_adds_epi8(_mm_xor_si128(own, top), by), top);
        let done = _mm_cvtsi128_si64(done).to_le_bytes();
        for (out, done) in out.iter_mut().zip(done) {
            *out = done;
        }
        at += 8;
    }
}
