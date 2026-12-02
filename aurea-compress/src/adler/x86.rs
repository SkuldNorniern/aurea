//! Adler-32 runs with AVX2 (32 bytes a step) or SSSE3 (16). Per step `sad` sums the bytes,
//! `maddubs` and `madd` sum them weighted by their place, and a third sum keeps the running byte
//! sums for the `n` times old `a` term. A run is at most [`RUN`] bytes, which no lane overflows.

use core::arch::x86_64::*;
use core::sync::atomic::{AtomicU8, Ordering};

use super::{Adler, MAX_RUN};

const UNKNOWN: u8 = 0;
const NONE: u8 = 1;
const SSSE3: u8 = 2;
const AVX2: u8 = 3;

static LEVEL: AtomicU8 = AtomicU8::new(UNKNOWN);

/// The longest run a kernel takes: whole 32 byte steps within [`MAX_RUN`].
const RUN: usize = MAX_RUN / 32 * 32;

/// Folds in what the fastest kernel this CPU runs can take; gives back the rest.
pub(super) fn update<'a>(adler: &mut Adler, bytes: &'a [u8]) -> &'a [u8] {
    let step = match level() {
        AVX2 => 32,
        SSSE3 => 16,
        _ => return bytes,
    };
    let whole = bytes.len() / step * step;
    let (body, rest) = bytes.split_at(whole);
    for run in body.chunks(RUN) {
        let (sum, weighted) = match level() {
            // SAFETY: `level` reports AVX2 only when CPUID and XGETBV show the CPU and OS run it.
            AVX2 => unsafe { avx2(run) },
            // SAFETY: `level` reports SSSE3 only when CPUID shows it.
            _ => unsafe { ssse3(run) },
        };
        adler.fold(run.len(), sum, weighted);
    }
    rest
}

fn level() -> u8 {
    match LEVEL.load(Ordering::Relaxed) {
        UNKNOWN => {
            let found = detect();
            LEVEL.store(found, Ordering::Relaxed);
            found
        }
        found => found,
    }
}

fn detect() -> u8 {
    // SAFETY: CPUID is always there on x86_64. Newer Rust made it safe, the MSRV still needs
    // the block.
    #[allow(unused_unsafe)]
    let (max, leaf1) = unsafe { (__cpuid(0).eax, __cpuid(1).ecx) };
    let ssse3 = leaf1 & (1 << 9) != 0;
    let osxsave_and_avx = leaf1 & (1 << 27) != 0 && leaf1 & (1 << 28) != 0;
    if max >= 7 && osxsave_and_avx {
        // SAFETY: as above.
        #[allow(unused_unsafe)]
        let leaf7 = unsafe { __cpuid_count(7, 0).ebx };
        // SAFETY: OSXSAVE is set, so XGETBV is legal, and it only reads XCR0.
        let xcr0 = unsafe { _xgetbv(0) };
        if leaf7 & (1 << 5) != 0 && xcr0 & 0b110 == 0b110 {
            return AVX2;
        }
    }
    if ssse3 { SSSE3 } else { NONE }
}

/// The byte sum and the weighted sum of `run`, a whole number of 32 byte steps.
#[target_feature(enable = "avx2")]
fn avx2(run: &[u8]) -> (u64, u64) {
    const WEIGHTS: [i8; 32] = [
        32, 31, 30, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 17, 16, 15, 14, 13, 12, 11, 10,
        9, 8, 7, 6, 5, 4, 3, 2, 1,
    ];
    let (steps, _) = run.as_chunks::<32>();
    let zero = _mm256_setzero_si256();
    let ones = _mm256_set1_epi16(1);
    // SAFETY: WEIGHTS is 32 bytes, read unaligned.
    let weights = unsafe { _mm256_loadu_si256(WEIGHTS.as_ptr().cast()) };
    let (mut sums, mut weighted, mut before) = (zero, zero, zero);
    for step in steps {
        // SAFETY: `step` is 32 bytes, read unaligned.
        let bytes = unsafe { _mm256_loadu_si256(step.as_ptr().cast()) };
        before = _mm256_add_epi32(before, sums);
        sums = _mm256_add_epi32(sums, _mm256_sad_epu8(bytes, zero));
        let pairs = _mm256_maddubs_epi16(bytes, weights);
        weighted = _mm256_add_epi32(weighted, _mm256_madd_epi16(pairs, ones));
    }
    let lanes = |v: __m256i| {
        let mut out = [0u32; 8];
        // SAFETY: `out` is 32 bytes.
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), v) };
        out.iter().map(|&x| u64::from(x)).sum::<u64>()
    };
    (lanes(sums), 32 * lanes(before) + lanes(weighted))
}

/// As [`avx2`], 16 bytes a step.
#[target_feature(enable = "ssse3")]
fn ssse3(run: &[u8]) -> (u64, u64) {
    const WEIGHTS: [i8; 16] = [16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1];
    let (steps, _) = run.as_chunks::<16>();
    let zero = _mm_setzero_si128();
    let ones = _mm_set1_epi16(1);
    // SAFETY: WEIGHTS is 16 bytes, read unaligned.
    let weights = unsafe { _mm_loadu_si128(WEIGHTS.as_ptr().cast()) };
    let (mut sums, mut weighted, mut before) = (zero, zero, zero);
    for step in steps {
        // SAFETY: `step` is 16 bytes, read unaligned.
        let bytes = unsafe { _mm_loadu_si128(step.as_ptr().cast()) };
        before = _mm_add_epi32(before, sums);
        sums = _mm_add_epi32(sums, _mm_sad_epu8(bytes, zero));
        let pairs = _mm_maddubs_epi16(bytes, weights);
        weighted = _mm_add_epi32(weighted, _mm_madd_epi16(pairs, ones));
    }
    let lanes = |v: __m128i| {
        let mut out = [0u32; 4];
        // SAFETY: `out` is 16 bytes.
        unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), v) };
        out.iter().map(|&x| u64::from(x)).sum::<u64>()
    };
    (lanes(sums), 16 * lanes(before) + lanes(weighted))
}

#[cfg(test)]
mod tests {
    use super::{AVX2, Adler, RUN, SSSE3, avx2, detect, ssse3};
    use alloc::vec::Vec;

    type Kernel = fn(&[u8]) -> (u64, u64);

    /// Each kernel this CPU runs folds to what the scalar code gives, not only the one picked.
    #[test]
    fn each_kernel_matches_the_scalar_code() {
        let level = detect();
        let mut seed = 0x1234_5678_u32;
        let bytes: Vec<u8> = (0..RUN * 3)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed.to_le_bytes()[0]
            })
            .collect();
        for len in [32, 64, 320, RUN, RUN * 3] {
            let mut want = Adler::default();
            want.scalar(&bytes[..len]);
            let mut kernels: Vec<Kernel> = Vec::new();
            if level >= SSSE3 {
                // SAFETY: the CPU runs SSSE3.
                kernels.push(|run| unsafe { ssse3(run) });
            }
            if level == AVX2 {
                // SAFETY: the CPU and OS run AVX2.
                kernels.push(|run| unsafe { avx2(run) });
            }
            for kernel in kernels {
                let mut got = Adler::default();
                for run in bytes[..len].chunks(RUN) {
                    let (sum, weighted) = kernel(run);
                    got.fold(run.len(), sum, weighted);
                }
                assert_eq!(got, want, "length {len}");
            }
        }
    }
}
