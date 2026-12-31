//! Samples between those of a picture: sums of eight in a line, times their factors.

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use super::avx2;

/// Where the samples are.
#[derive(Clone, Copy)]
pub(crate) struct Lines<'a, S> {
    pub(crate) samples: &'a [S],
    /// From one row to the next.
    pub(crate) stride: usize,
    /// From one sample of a sum to the next: 1 across, or as from one row to the next.
    pub(crate) step: usize,
}

/// Puts the sums of bytes times 128ths in the rows of `out`, or their means with what is there. Rows
/// have 4 bytes or whole eights, and `lines` have eights. `None` when this processor has no
/// faster way than lanes, and nothing is done.
#[inline]
pub(crate) fn bytes<'a>(
    lines: Lines<'_, u8>,
    taps: [i16; 8],
    mean: bool,
    out: impl Iterator<Item = &'a mut [u8]>,
) -> Option<()> {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    if avx2::is_there() {
        // SAFETY: AVX2 is there.
        unsafe { x86::weigh(lines, taps, mean, out) };
        return Some(());
    }
    let _ = (lines, taps, mean, out);
    None
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    #[test]
    fn sums_are_rounded_and_stay_bytes() {
        let mut state = 7_u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // often at the ends
            [0, 255, (state >> 9) as u8, (state >> 17) as u8][(state >> 30) as usize]
        };
        let samples: Vec<u8> = (0..64 * 12).map(|_| next()).collect();
        for taps in [
            [-3, -1, 32, 64, 38, 1, -3, 0],
            [-3, 7, -22, 108, 45, -14, 7, 0],
            [0, 1, -5, 126, 8, -3, 1, 0],
        ] {
            for (step, width) in [(1, 56), (1, 4), (64, 64), (64, 24)] {
                for mean in [false, true] {
                    let lines = Lines {
                        samples: &samples,
                        stride: 64,
                        step,
                    };
                    let there = samples[..64 * 4].to_vec();
                    let mut out = there.clone();
                    let rows = out.chunks_mut(64).map(|row| &mut row[..width]);
                    if bytes(lines, taps, mean, rows).is_none() {
                        return;
                    }
                    for (at, &value) in out.iter().enumerate() {
                        let sample = |tap: usize| i32::from(samples[at + tap * step]);
                        let sum: i32 = (0..8).map(|tap| sample(tap) * i32::from(taps[tap])).sum();
                        let sum = ((sum + 64) >> 7).clamp(0, 255);
                        let was = i32::from(there[at]);
                        let want = match (at % 64 < width, mean) {
                            (true, false) => sum,
                            (true, true) => (sum + was + 1) >> 1,
                            (false, _) => was,
                        };
                        assert_eq!(i32::from(value), want);
                    }
                }
            }
        }
    }
}
