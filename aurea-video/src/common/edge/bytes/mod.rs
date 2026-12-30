//! Sixteen samples of a byte.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[allow(unsafe_code)]
mod aarch64;
#[cfg(any(
    test,
    not(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        all(target_arch = "aarch64", target_feature = "neon")
    ))
))]
#[cfg_attr(test, allow(dead_code))]
mod plain;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

use core::array;

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
pub(crate) use aarch64::Bytes;
#[cfg(not(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
pub(crate) use plain::Bytes;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
pub(crate) use x86::Bytes;

use super::{Limits, Near};
use crate::common::lane::{Lane, Short};

impl Limits<Bytes> {
    /// With the [`limits`](super::limits) of the first eight places and the last.
    #[inline(always)]
    pub(crate) fn of(first: [u16; 3], last: [u16; 3]) -> Self {
        let limit = |of: usize| Bytes::pair(first[of] as u8, last[of] as u8);
        Self {
            near: limit(0),
            edge: limit(1),
            high: limit(2),
            flat: Bytes::pair(1, 1),
            depth: 8,
        }
    }
}

/// [`Near::smooth`] of lanes that are taken apart in halves and put together again.
#[inline(always)]
fn smooth_halves<L: Near, const N: usize, const R: usize, const SHIFT: i32>(
    near: &[L; N],
    halves: impl Fn(L) -> [Short; 2],
    of_halves: impl Fn([Short; 2]) -> L,
) -> [L; N] {
    let first = N / 2 - R - 1;
    let mut both = [[Lane::zero(); N]; 2];
    for (at, lane) in near.iter().enumerate().skip(first).take(2 * R + 2) {
        [both[0][at], both[1][at]] = halves(*lane);
    }
    let [low, high] = both.map(|half| <Short as Near>::smooth::<N, R, SHIFT>(&half));
    let mut out = *near;
    for at in first + 1..first + 1 + 2 * R {
        out[at] = of_halves([low[at], high[at]]);
    }
    out
}

impl Bytes {
    /// Four times each, or twice each in the first eight places and any others behind them.
    #[inline(always)]
    pub(crate) fn repeated([a, b, c, d]: [u8; 4], is_twice: bool) -> Self {
        let all = [a, b, c, d, 0, 0, 0, 0];
        let twice = Self::of_two(all, all);
        if is_twice { twice } else { twice.mix(twice)[0] }
    }

    /// The columns of 16 rows of 8.
    #[inline(always)]
    pub(crate) fn columns_8(rows: impl Fn(usize) -> [u8; 8]) -> [Self; 8] {
        let mut lanes = array::from_fn(|row| Self::of_two(rows(row), rows(row + 8)));
        // each round takes both halves in turns
        for _ in 0..3 {
            lanes = mixed(lanes);
        }
        lanes
    }

    /// The rows of 8 columns, two in each.
    #[inline(always)]
    pub(crate) fn rows_8(mut lanes: [Self; 8]) -> [Self; 8] {
        for _ in 0..3 {
            lanes = mixed(lanes);
        }
        lanes
    }

    /// The rows of 4 columns.
    #[inline(always)]
    pub(crate) fn rows_4(mut lanes: [Self; 4]) -> [[[u8; 4]; 4]; 4] {
        for _ in 0..2 {
            lanes = mixed(lanes);
        }
        lanes.map(|lane| {
            let [a, b] = lane.two().map(|half| {
                let [a, b, c, d, e, f, g, h] = half;
                [[a, b, c, d], [e, f, g, h]]
            });
            [a[0], a[1], b[0], b[1]]
        })
    }

    /// Rows of 16 become columns.
    #[inline(always)]
    pub(crate) fn turned(mut lanes: [Self; 16]) -> [Self; 16] {
        for _ in 0..4 {
            lanes = mixed(lanes);
        }
        lanes
    }
}

/// The samples of each lane and the one half of them further, in turns.
#[inline(always)]
fn mixed<const N: usize>(lanes: [Bytes; N]) -> [Bytes; N] {
    let mut out = lanes;
    for at in 0..N / 2 {
        [out[2 * at], out[2 * at + 1]] = lanes[at].mix(lanes[at + N / 2]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::edge::{is_kept, is_steep, narrow};

    /// What each step on two of them gives.
    macro_rules! pairs {
        ($one:expr, $other:expr) => {
            [
                $one.mean($other),
                $one.plus($other),
                $one.less($other),
                $one.least($other),
                $one.most($other),
                $one.odd($other),
                $one.inverse(),
            ]
            .map(|lane| lane.two())
        };
    }

    /// What each step gives on the same samples.
    fn steps<L: Near>(near: [L; 16], limits: &Limits<L>) -> [L; 48] {
        let kept = is_kept(&near, 4, limits);
        let steep = is_steep(&near, 1..8, limits);
        let mut narrowed = near;
        narrow(&mut narrowed, limits);
        let small = L::smooth::<16, 3, 3>(&near);
        let large = L::smooth::<16, 7, 4>(&near);
        array::from_fn(|at| match at / 16 {
            0 => kept.pick(near[at], narrowed[at]),
            1 => steep.pick(small[at % 16], near[at % 16]),
            _ => large[at % 16],
        })
    }

    #[test]
    fn bytes_are_the_same_with_and_without_a_module_for_the_processor() {
        let mut state = 7_u32;
        for round in 0..2000 {
            let mut next = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 20) as u8
            };
            // close to each other in every second round
            let from = next();
            let samples: [[u8; 16]; 16] = array::from_fn(|_| {
                array::from_fn(|_| {
                    if round % 2 == 0 {
                        next()
                    } else {
                        from.saturating_add(next() % 6)
                    }
                })
            });
            let limits: [[u8; 2]; 4] = array::from_fn(|_| [next() % 64, next() % 16]);
            let own = steps(
                samples.map(|samples| Bytes::load(&samples)),
                &Limits {
                    near: Bytes::pair(limits[0][0], limits[0][1]),
                    edge: Bytes::pair(limits[1][0], limits[1][1]),
                    high: Bytes::pair(limits[2][0], limits[2][1]),
                    flat: Bytes::pair(limits[3][0], limits[3][1]),
                    depth: 8,
                },
            );
            let want = steps(
                samples.map(|samples| plain::Bytes::load(&samples)),
                &Limits {
                    near: plain::Bytes::pair(limits[0][0], limits[0][1]),
                    edge: plain::Bytes::pair(limits[1][0], limits[1][1]),
                    high: plain::Bytes::pair(limits[2][0], limits[2][1]),
                    flat: plain::Bytes::pair(limits[3][0], limits[3][1]),
                    depth: 8,
                },
            );
            assert_eq!(own.map(Bytes::two), want.map(plain::Bytes::two));
            let [one, other] = [&samples[0], &samples[1]];
            let own = pairs!(Bytes::load(one), Bytes::load(other));
            let want = pairs!(plain::Bytes::load(one), plain::Bytes::load(other));
            assert_eq!(own, want);
        }
    }

    #[test]
    fn rows_become_columns_and_rows_again() {
        let rows: [[u8; 16]; 16] = array::from_fn(|row| array::from_fn(|at| (16 * row + at) as u8));
        let whole = rows.map(|row| Bytes::load(&row));
        let column = |at: usize| [0, 8].map(|from| array::from_fn(|row| rows[from + row][at]));
        assert_eq!(Bytes::turned(whole).map(Bytes::two), array::from_fn(column));
        let first = |row: usize| array::from_fn(|at| rows[row][at]);
        let columns = Bytes::columns_8(first);
        assert_eq!(columns.map(Bytes::two), array::from_fn(column));
        assert_eq!(Bytes::low(&first(3)).two(), [first(3), [0; 8]]);
        let two = |at: usize| [first(2 * at), first(2 * at + 1)];
        let four = Bytes::rows_4([columns[2], columns[3], columns[4], columns[5]]);
        let part = |row: usize| array::from_fn(|at| rows[row][2 + at]);
        assert!(four.into_iter().flatten().eq((0..16).map(part)));
        assert_eq!(Bytes::rows_8(columns).map(Bytes::two), array::from_fn(two));
    }
}
