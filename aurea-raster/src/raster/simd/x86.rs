//! SSE2 (the x86_64 baseline) and AVX2 kernels for the constant-alpha sRGB span. Every lane
//! computes `(s * a + d * (255 - a) + 127) / 255` on 16-bit values, which fit: the sum is at
//! most `255 * 255 + 127`. Alpha lanes use `s = 255` and no rounding term, which gives
//! `a + floor(d * (255 - a) / 255)` as the scalar does.

use core::arch::x86_64::*;
use core::sync::atomic::{AtomicU8, Ordering};

use super::over_scalar;

const UNKNOWN: u8 = 0;
const SSE2: u8 = 1;
const AVX2: u8 = 2;

static LEVEL: AtomicU8 = AtomicU8::new(UNKNOWN);

/// Source-over across `pixels` with the fastest kernel this CPU runs.
pub(super) fn over_const(pixels: &mut [u32], rgb: u32, alpha: u8) {
    match level() {
        // SAFETY: `level` reports AVX2 only when CPUID and XGETBV show the CPU and the OS run it.
        AVX2 => unsafe { avx2(pixels, rgb, alpha) },
        // SAFETY: SSE2 is part of the x86_64 baseline.
        _ => unsafe { sse2(pixels, rgb, alpha) },
    }
}

fn level() -> u8 {
    match LEVEL.load(Ordering::Relaxed) {
        UNKNOWN => {
            let found = if avx2_enabled() { AVX2 } else { SSE2 };
            LEVEL.store(found, Ordering::Relaxed);
            found
        }
        found => found,
    }
}

fn avx2_enabled() -> bool {
    // SAFETY: CPUID is always there on x86_64. Newer Rust made it safe, the MSRV still needs the block.
    #[allow(unused_unsafe)]
    let (leaf1, leaf7) = unsafe {
        if __cpuid(0).eax < 7 {
            return false;
        }
        (__cpuid(1).ecx, __cpuid_count(7, 0).ebx)
    };
    let osxsave_and_avx = leaf1 & (1 << 27) != 0 && leaf1 & (1 << 28) != 0;
    if !osxsave_and_avx || leaf7 & (1 << 5) == 0 {
        return false;
    }
    // SAFETY: OSXSAVE is set, so XGETBV is legal, and it only reads XCR0.
    let xcr0 = unsafe { _xgetbv(0) };
    xcr0 & 0b110 == 0b110
}

/// The two register images a kernel blends: `B` and `R` in the low and high halves of each
/// 32-bit lane, and `G` with `255` (the alpha lane's source) in the other pair.
fn source_images(rgb: u32) -> (u32, u32) {
    let rb = ((rgb >> 16) & 0xff) << 16 | (rgb & 0xff);
    let ag = ((rgb >> 8) & 0xff) | (255 << 16);
    (rb, ag)
}

#[target_feature(enable = "sse2")]
fn sse2(pixels: &mut [u32], rgb: u32, alpha: u8) {
    let (rb_src, ag_src) = source_images(rgb);
    let a = _mm_set1_epi16(i16::from(alpha));
    let ia = _mm_set1_epi16(i16::from(255 - alpha));
    let rb_src = _mm_set1_epi32(rb_src as i32);
    let ag_src = _mm_set1_epi32(ag_src as i32);
    let round_rb = _mm_set1_epi16(127);
    let round_ag = _mm_set1_epi32(127);
    let low_bytes = _mm_set1_epi32(0x00ff_00ff);
    let zero = _mm_setzero_si128();
    let (blocks, rest) = pixels.as_chunks_mut::<4>();
    for block in blocks {
        // SAFETY: `block` is four `u32`s, 16 bytes, so the unaligned load and store stay inside it.
        unsafe {
            let px = _mm_loadu_si128(block.as_ptr().cast());
            let transparent = _mm_cmpeq_epi32(_mm_srli_epi32(px, 24), zero);
            if _mm_movemask_ps(_mm_castsi128_ps(transparent)) != 0 {
                for p in block {
                    *p = over_scalar(*p, rgb, u32::from(alpha));
                }
                continue;
            }
            let rb = _mm_and_si128(px, low_bytes);
            let ag = _mm_and_si128(_mm_srli_epi32(px, 8), low_bytes);
            let rb = mix16(rb, rb_src, a, ia, round_rb);
            let ag = mix16(ag, ag_src, a, ia, round_ag);
            let out = _mm_or_si128(rb, _mm_slli_epi32(ag, 8));
            _mm_storeu_si128(block.as_mut_ptr().cast(), out);
        }
    }
    for p in rest {
        *p = over_scalar(*p, rgb, u32::from(alpha));
    }
}

/// `floor((src * a + dst * (255 - a) + round) / 255)` in each 16-bit lane.
#[inline(always)]
unsafe fn mix16(dst: __m128i, src: __m128i, a: __m128i, ia: __m128i, round: __m128i) -> __m128i {
    // SAFETY: SSE2 is part of the x86_64 baseline.
    unsafe {
        let t = _mm_add_epi16(
            _mm_add_epi16(_mm_mullo_epi16(src, a), _mm_mullo_epi16(dst, ia)),
            round,
        );
        // `(t + 1 + (t >> 8)) >> 8` is `t / 255` for every `t` up to 65152, the largest sum here.
        _mm_srli_epi16(
            _mm_add_epi16(_mm_add_epi16(t, _mm_set1_epi16(1)), _mm_srli_epi16(t, 8)),
            8,
        )
    }
}

#[target_feature(enable = "avx2")]
fn avx2(pixels: &mut [u32], rgb: u32, alpha: u8) {
    let (rb_src, ag_src) = source_images(rgb);
    let a = _mm256_set1_epi16(i16::from(alpha));
    let ia = _mm256_set1_epi16(i16::from(255 - alpha));
    let rb_src = _mm256_set1_epi32(rb_src as i32);
    let ag_src = _mm256_set1_epi32(ag_src as i32);
    let round_rb = _mm256_set1_epi16(127);
    let round_ag = _mm256_set1_epi32(127);
    let low_bytes = _mm256_set1_epi32(0x00ff_00ff);
    let zero = _mm256_setzero_si256();
    let (blocks, rest) = pixels.as_chunks_mut::<8>();
    for block in blocks {
        // SAFETY: `block` is eight `u32`s, 32 bytes, so the unaligned load and store stay inside it.
        unsafe {
            let px = _mm256_loadu_si256(block.as_ptr().cast());
            let transparent = _mm256_cmpeq_epi32(_mm256_srli_epi32(px, 24), zero);
            if _mm256_movemask_ps(_mm256_castsi256_ps(transparent)) != 0 {
                for p in block {
                    *p = over_scalar(*p, rgb, u32::from(alpha));
                }
                continue;
            }
            let rb = _mm256_and_si256(px, low_bytes);
            let ag = _mm256_and_si256(_mm256_srli_epi32(px, 8), low_bytes);
            let rb = mix16_256(rb, rb_src, a, ia, round_rb);
            let ag = mix16_256(ag, ag_src, a, ia, round_ag);
            let out = _mm256_or_si256(rb, _mm256_slli_epi32(ag, 8));
            _mm256_storeu_si256(block.as_mut_ptr().cast(), out);
        }
    }
    for p in rest {
        *p = over_scalar(*p, rgb, u32::from(alpha));
    }
}

/// [`mix16`] over 256-bit registers.
#[target_feature(enable = "avx2")]
#[inline]
fn mix16_256(dst: __m256i, src: __m256i, a: __m256i, ia: __m256i, round: __m256i) -> __m256i {
    let t = _mm256_add_epi16(
        _mm256_add_epi16(_mm256_mullo_epi16(src, a), _mm256_mullo_epi16(dst, ia)),
        round,
    );
    _mm256_srli_epi16(
        _mm256_add_epi16(
            _mm256_add_epi16(t, _mm256_set1_epi16(1)),
            _mm256_srli_epi16(t, 8),
        ),
        8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sse2_span_matches_the_scalar_over() {
        super::super::assert_matches_scalar(|p, rgb, a| {
            // SAFETY: SSE2 is part of the x86_64 baseline.
            unsafe { sse2(p, rgb, a) }
        });
    }

    #[test]
    fn the_avx2_span_matches_the_scalar_over() {
        if level() != AVX2 {
            return;
        }
        super::super::assert_matches_scalar(|p, rgb, a| {
            // SAFETY: `level` is AVX2, so CPUID and XGETBV showed the CPU and OS run it.
            unsafe { avx2(p, rgb, a) }
        });
    }
}
