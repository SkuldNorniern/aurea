//! Predictions with more bits than samples have, 14 of them and a sign, before they are weighed.

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use super::avx2;
use super::lane::{Lane, Samples, Short, Sums, Total};
use super::sample::{Sample, by_eight};
use super::weigh::Lines;

/// Values from one row to the next. A row has room for whole eights.
pub(crate) const STRIDE: usize = 64;
/// The bits of a value.
pub(crate) const BITS: u8 = 14;

/// Rows of values, [`STRIDE`] or another multiple of 8 from one to the next.
pub(crate) struct Rows<'a> {
    pub(crate) values: &'a mut [u16],
    pub(crate) stride: usize,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

/// What is done with sums to make 16 bits of them: some are added, and the lowest bits left out.
#[derive(Clone, Copy)]
pub(crate) struct Cut {
    pub(crate) more: i32,
    pub(crate) shift: u32,
}

/// Does a function of `x86` where its processor has AVX2, and returns.
macro_rules! with_avx2 {
    ($call:expr) => {
        #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
        if avx2::is_there() {
            // SAFETY: AVX2 is there.
            #[allow(unsafe_code)]
            unsafe {
                $call
            };
            return;
        }
    };
}

/// The sums of bytes times their factors, which have all bits.
#[inline]
pub(crate) fn raise_bytes<const N: usize>(lines: Lines<'_, u8>, by: [i16; N], out: Rows<'_>) {
    with_avx2!(x86::raise_bytes(lines, by, out));
    in_lanes(lines, out, |lanes: [Short; N]| {
        let mut sum = lanes[0].times(by[0]);
        for (lane, by) in lanes.iter().zip(by).skip(1) {
            sum = sum.plus(lane.times(by));
        }
        sum
    });
}

/// [`raise_bytes`] whose sums are rounded by `shift` bits, then less a `bias`.
#[inline]
pub(crate) fn round_bytes<const N: usize>(
    lines: Lines<'_, u8>,
    by: [i16; N],
    (shift, bias): (u32, i16),
    out: Rows<'_>,
) {
    with_avx2!(x86::round_bytes(lines, by, (shift, bias), out));
    in_lanes(lines, out, |lanes: [Short; N]| {
        let mut sum = lanes[0].times(by[0]);
        for (lane, by) in lanes.iter().zip(by).skip(1) {
            sum = sum.plus(lane.times(by));
        }
        sum.round(shift, 0).minus(Short::all(bias))
    });
}

/// The sums of values times their factors, made as short as `cut` tells.
#[inline]
pub(crate) fn raise<const N: usize>(lines: Lines<'_, u16>, by: [i16; N], cut: Cut, out: Rows<'_>) {
    with_avx2!(x86::raise(lines, by, cut, out));
    in_lanes(lines, out, |lanes: [Short; N]| {
        let pair = |at: usize| Sums::of([lanes[at], lanes[at + 1]], [by[at], by[at + 1]]);
        let mut sum = pair(0);
        for at in (2..N).step_by(2) {
            sum = sum.plus(pair(at));
        }
        sum.more(cut.more).right(cut.shift)
    });
}

/// Samples of `depth` as they are, with more bits.
#[inline]
pub(crate) fn widen<S: Sample>(samples: &[S], stride: usize, depth: u8, out: Rows<'_>) {
    let lines = Lines {
        samples,
        stride,
        step: 0,
    };
    let up = 1 << (BITS - depth);
    in_lanes(lines, out, |[lane]: [Short; 1]| lane.times(up));
}

#[inline(always)]
fn in_lanes<S: Sample, const N: usize>(
    lines: Lines<'_, S>,
    out: Rows<'_>,
    sum: impl Fn([Short; N]) -> Short,
) {
    let rows = out.values.chunks_mut(out.stride).take(out.height);
    for (row, out) in rows
        .map(|row| &mut row[..out.width.next_multiple_of(8)])
        .enumerate()
    {
        let line = &lines.samples[row * lines.stride..];
        for (at, out) in out.as_chunks_mut().0.iter_mut().enumerate() {
            let mut lanes = [Short::zero(); N];
            for (tap, lane) in lanes.iter_mut().enumerate() {
                let samples = line[tap * lines.step + 8 * at..].first_chunk();
                *lane = samples.map_or(Short::zero(), S::load);
            }
            sum(lanes).store(out);
        }
    }
}

#[inline]
pub(crate) fn mean_bytes<'a>(both: [&[u16]; 2], out: impl Iterator<Item = &'a mut [u8]>) {
    with_avx2!(x86::mean_bytes(both, out));
    mean_in_lanes(both, 8, out);
}

#[inline]
pub(crate) fn mean<'a>(both: [&[u16]; 2], depth: u8, out: impl Iterator<Item = &'a mut [u16]>) {
    with_avx2!(x86::mean(both, depth, out));
    mean_in_lanes(both, depth, out);
}

#[inline(always)]
fn mean_in_lanes<'a, S: Sample>(
    both: [&[u16]; 2],
    depth: u8,
    out: impl Iterator<Item = &'a mut [S]>,
) {
    let most = Short::all(S::most(depth).cast_signed());
    let rows = both[0].chunks(STRIDE).zip(both[1].chunks(STRIDE));
    for ((one, other), out) in rows.zip(out) {
        let lanes = one.as_chunks().0.iter().zip(other.as_chunks().0);
        for ((one, other), out) in lanes.zip(out.chunks_mut(8)) {
            let sum = <Short as Samples>::load(one).sum(Samples::load(other), i16::MAX.into());
            let mean = sum.round(u32::from(BITS + 1 - depth), 0);
            by_eight(out, |out| S::store(mean.within(Short::zero(), most), out));
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;

    const LUMA: [i16; 8] = [-1, 4, -11, 40, 40, -11, 4, -1];

    /// Values up to `most`, often at the ends.
    fn values(count: usize, most: u16) -> Vec<u16> {
        let mut state = 7_u32;
        let next = |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let any = (state >> 9) as u16 & most;
            [0, most, any, any][(state >> 30) as usize]
        };
        (0..count).map(next).collect()
    }

    #[test]
    fn sums_keep_their_bits_and_means_round_to_samples() {
        let deep = values(80 * 24, 1023);
        let bytes: Vec<u8> = values(80 * 24, 255)
            .iter()
            .map(|value| *value as u8)
            .collect();
        for (width, step) in [(64, 1), (40, 80), (24, 1), (12, 80), (4, 1)] {
            let mut both = [vec![0; STRIDE * 16], vec![0; STRIDE * 16]];
            let [one, other] = &mut both;
            let rows = |values| Rows {
                values,
                stride: STRIDE,
                width,
                height: 16,
            };
            let (stride, by) = (80, LUMA);
            raise_bytes(
                Lines {
                    samples: &bytes,
                    stride,
                    step,
                },
                by,
                rows(one),
            );
            raise(
                Lines {
                    samples: &deep,
                    stride,
                    step,
                },
                by,
                Cut { more: 3, shift: 2 },
                rows(other),
            );
            let sum = |at: usize, value: &dyn Fn(usize) -> i32| -> i32 {
                (0..8)
                    .map(|tap| value(at + tap * step) * i32::from(by[tap]))
                    .sum()
            };
            let mut out = vec![0_u8; STRIDE * 16];
            mean_bytes(
                [one, other],
                out.chunks_mut(STRIDE).map(|row| &mut row[..width]),
            );
            let mut wide = vec![0_u16; STRIDE * 16];
            mean(
                [one, other],
                10,
                wide.chunks_mut(STRIDE).map(|row| &mut row[..width]),
            );
            for at in 0..STRIDE * 16 {
                let (x, y) = (at % STRIDE, at / STRIDE);
                if x >= width {
                    assert_eq!((out[at], wide[at]), (0, 0));
                    continue;
                }
                let from = y * stride + x;
                let first = sum(from, &|at| bytes[at].into());
                let second = (sum(from, &|at| deep[at].into()) + 3) >> 2;
                assert_eq!(
                    [one[at], other[at]].map(u16::cast_signed).map(i32::from),
                    [first, second]
                );
                let mean = (first + second + 64) >> 7;
                assert_eq!(i32::from(out[at]), mean.clamp(0, 255));
                let mean = (first + second + 16) >> 5;
                assert_eq!(i32::from(wide[at]), mean.clamp(0, 1023));
            }
        }
    }
}
