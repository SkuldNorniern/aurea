//! With AVX2, on processors that have it.

use core::arch::x86_64::*;
use core::sync::atomic::{AtomicU8, Ordering};

use super::Lines;

/// Whether the processor and the system have AVX2.
#[inline]
pub(super) fn is_there() -> bool {
    const UNKNOWN: u8 = 2;
    static FOUND: AtomicU8 = AtomicU8::new(UNKNOWN);
    let found = FOUND.load(Ordering::Relaxed);
    if found != UNKNOWN {
        return found == 1;
    }
    let found = find();
    FOUND.store(u8::from(found), Ordering::Relaxed);
    found
}

#[cold]
// not all supported compilers have these as safe
#[allow(unused_unsafe)]
fn find() -> bool {
    /// XSAVE in use by the system, and AVX.
    const AVX: u32 = 1 << 27 | 1 << 28;
    const AVX2: u32 = 1 << 5;
    /// The registers that the system keeps.
    const KEPT: u64 = 0b110;
    #[target_feature(enable = "xsave")]
    fn kept() -> u64 {
        // SAFETY: XSAVE is there and in use.
        unsafe { _xgetbv(0) }
    }
    // SAFETY: every `x86_64` processor has CPUID.
    let (most, first) = unsafe { (__cpuid(0).eax, __cpuid(1).ecx) };
    if most < 7 || first & AVX != AVX {
        return false;
    }
    // SAFETY: as above, and there is a leaf 7.
    let seventh = unsafe { __cpuid_count(7, 0).ebx };
    // SAFETY: the system has XSAVE in use, as asked above.
    seventh & AVX2 != 0 && unsafe { kept() } & KEPT == KEPT
}

/// The factors by two, for samples of two rows in turns.
#[derive(Clone, Copy)]
struct Taps([__m256i; 4]);

impl Taps {
    #[target_feature(enable = "avx2")]
    fn new(taps: [i16; 8]) -> Self {
        let pair = |at: usize| {
            let (low, high) = (taps[2 * at] & 0xFF, taps[2 * at + 1]);
            _mm256_set1_epi16(low | high << 8)
        };
        Self([pair(0), pair(1), pair(2), pair(3)])
    }

    /// The rounded sums of pairs of samples from both of each two rows.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn sum(self, pairs: [__m256i; 4]) -> __m256i {
        let [a, b, c, d] = pairs;
        let outer = _mm256_add_epi16(
            _mm256_maddubs_epi16(a, self.0[0]),
            _mm256_maddubs_epi16(d, self.0[3]),
        );
        let (b, c) = (
            _mm256_maddubs_epi16(b, self.0[1]),
            _mm256_maddubs_epi16(c, self.0[2]),
        );
        // the larger one last, so that it is beyond the end only where the whole sum is
        let sum = _mm256_add_epi16(outer, _mm256_min_epi16(b, c));
        let sum = _mm256_adds_epi16(sum, _mm256_max_epi16(b, c));
        _mm256_srai_epi16::<7>(_mm256_adds_epi16(sum, _mm256_set1_epi16(64)))
    }
}

/// See [`bytes`](super::bytes).
#[target_feature(enable = "avx2")]
pub(super) fn weigh<'a>(
    lines: Lines<'_, u8>,
    taps: [i16; 8],
    mean: bool,
    out: impl Iterator<Item = &'a mut [u8]>,
) {
    let Lines {
        samples,
        stride,
        step,
    } = lines;
    let taps = Taps::new(taps);
    for (row, out) in out.enumerate() {
        let line = &samples[row * stride..];
        // all eight rows are as long as this
        let line = &line[..7 * step + out.len().next_multiple_of(8)];
        let mut at = 0;
        let (wide, rest) = out.as_chunks_mut::<32>();
        for out in wide {
            // SAFETY: there are 32 bytes from `at` on in each row, and in `out`.
            unsafe { weigh_32(line.as_ptr().add(at), step, taps, mean, out) };
            at += 32;
        }
        let (wide, rest) = rest.as_chunks_mut::<16>();
        for out in wide {
            // SAFETY: there are 16 bytes from `at` on in each row, and in `out`.
            unsafe { weigh_16(line.as_ptr().add(at), step, taps, mean, out) };
            at += 16;
        }
        for out in rest.chunks_mut(8) {
            // SAFETY: there are 8 bytes from `at` on in each row.
            unsafe { weigh_8(line.as_ptr().add(at), step, taps, mean, out) };
            at += 8;
        }
    }
}

/// # Safety
///
/// 32 bytes can be read at `from` and at seven places after it, `step` from one to the next.
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn weigh_32(from: *const u8, step: usize, taps: Taps, mean: bool, out: &mut [u8; 32]) {
    // SAFETY: as the caller says.
    let row = |at: usize| unsafe { _mm256_loadu_si256(from.add(at * step).cast()) };
    let pair = |at: usize| {
        let (one, other) = (row(2 * at), row(2 * at + 1));
        (
            _mm256_unpacklo_epi8(one, other),
            _mm256_unpackhi_epi8(one, other),
        )
    };
    let [a, b, c, d] = [pair(0), pair(1), pair(2), pair(3)];
    let low = taps.sum([a.0, b.0, c.0, d.0]);
    let high = taps.sum([a.1, b.1, c.1, d.1]);
    let mut done = _mm256_packus_epi16(low, high);
    let to: *mut __m256i = out.as_mut_ptr().cast();
    // SAFETY: `to` is 32 bytes to read and write.
    unsafe {
        if mean {
            done = _mm256_avg_epu8(done, _mm256_loadu_si256(to));
        }
        _mm256_storeu_si256(to, done);
    }
}

/// # Safety
///
/// 16 bytes can be read at `from` and at seven places after it, `step` from one to the next.
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn weigh_16(from: *const u8, step: usize, taps: Taps, mean: bool, out: &mut [u8; 16]) {
    let pair = |at: usize| {
        // SAFETY: as the caller says.
        let row = |at: usize| unsafe { _mm_loadu_si128(from.add(at * step).cast()) };
        let (one, other) = (row(2 * at), row(2 * at + 1));
        let (low, high) = (_mm_unpacklo_epi8(one, other), _mm_unpackhi_epi8(one, other));
        _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(low), high)
    };
    let sum = taps.sum([pair(0), pair(1), pair(2), pair(3)]);
    let (low, high) = (
        _mm256_castsi256_si128(sum),
        _mm256_extracti128_si256::<1>(sum),
    );
    let mut done = _mm_packus_epi16(low, high);
    let to: *mut __m128i = out.as_mut_ptr().cast();
    // SAFETY: `to` is 16 bytes to read and write.
    unsafe {
        if mean {
            done = _mm_avg_epu8(done, _mm_loadu_si128(to));
        }
        _mm_storeu_si128(to, done);
    }
}

/// `out` has 8 bytes or 4.
///
/// # Safety
///
/// 8 bytes can be read at `from` and at seven places after it, `step` from one to the next.
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn weigh_8(from: *const u8, step: usize, taps: Taps, mean: bool, out: &mut [u8]) {
    let pair = |at: usize| {
        // SAFETY: as the caller says.
        let row = |at: usize| unsafe { _mm_loadl_epi64(from.add(at * step).cast()) };
        _mm256_castsi128_si256(_mm_unpacklo_epi8(row(2 * at), row(2 * at + 1)))
    };
    let sum = _mm256_castsi256_si128(taps.sum([pair(0), pair(1), pair(2), pair(3)]));
    let done = _mm_packus_epi16(sum, sum);
    if let Some(out) = out.first_chunk_mut::<8>() {
        let there = _mm_cvtsi64_si128(i64::from_le_bytes(*out));
        let done = if mean {
            _mm_avg_epu8(done, there)
        } else {
            done
        };
        *out = _mm_cvtsi128_si64(done).to_le_bytes();
    } else if let Some(out) = out.first_chunk_mut::<4>() {
        let there = _mm_cvtsi32_si128(i32::from_le_bytes(*out));
        let done = if mean {
            _mm_avg_epu8(done, there)
        } else {
            done
        };
        *out = _mm_cvtsi128_si32(done).to_le_bytes();
    }
}
