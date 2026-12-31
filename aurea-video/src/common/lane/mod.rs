//! Eight values that transforms go through together, one of each row or column.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[allow(unsafe_code)]
mod aarch64;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
pub(crate) mod broad;
#[cfg(any(
    test,
    not(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        all(target_arch = "aarch64", target_feature = "neon")
    ))
))]
mod plain;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

use core::array;

/// Values of 16 bits, enough for the transforms of 8-bit samples.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
pub(crate) use aarch64::{Short, Sums, four};
#[cfg(not(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
pub(crate) use plain::{Short, Sums, four};
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
pub(crate) use x86::{Short, Sums, four};

/// One of four values that was read, by where its part of the range is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Found {
    pub(crate) symbol: usize,
    pub(crate) low: u32,
    pub(crate) high: u32,
}

/// Values of 32 bits, for deeper samples.
pub(crate) type Long = [i32; 8];

/// [`Long`] with products of 64 bits.
#[derive(Clone, Copy)]
pub(crate) struct Wide([i32; 8]);

/// The steps of a transform on eight values. Those that do not fit are from a damaged file, and what
/// comes of them is any value.
pub(crate) trait Lane: Copy {
    fn zero() -> Self;

    fn new(values: [i32; 8]) -> Self;

    /// Each sum, `most` or one below its negative at the ends.
    fn sum(self, other: Self, most: i32) -> Self;

    fn difference(self, other: Self, most: i32) -> Self;

    /// The sum of both times their factors, without the lowest `N` bits, rounded.
    fn mix<const N: i32>(self, by: i32, other: Self, other_by: i32) -> Self;

    /// [`mix`](Self::mix) of four.
    fn mix_4<const N: i32>(lanes: [Self; 4], by: [i32; 4]) -> Self;

    /// Without the lowest `shift` bits, rounded, from `-limit` up to below `limit`.
    fn round(self, shift: u32, limit: i32) -> Self;

    /// Adds the values, without their lowest `N` bits, to samples that are `most` at most.
    fn add_to<const N: i32>(self, samples: &mut [u16; 8], most: u16);

    /// Rows become columns.
    fn turned(lanes: [Self; 8]) -> [Self; 8];
}

/// More steps on eight samples, of 12 bits at most, or on what tells which of them are meant: all bits
/// or none.
pub(crate) trait Samples: Lane {
    fn load(samples: &[u16; 8]) -> Self;

    fn store(self, samples: &mut [u16; 8]);

    fn all(value: i16) -> Self;

    /// The sum of 16 bits without a sign.
    fn plus(self, other: Self) -> Self;

    fn minus(self, other: Self) -> Self;

    /// How far values are from each other.
    fn apart(self, other: Self) -> Self;

    /// Which ones are above those of `other`.
    fn above(self, other: Self) -> Self;

    fn or(self, other: Self) -> Self;

    /// Whether all are meant.
    fn every(self) -> bool;

    /// The values of `yes` that are meant, and the others of `no`.
    fn pick(self, yes: Self, no: Self) -> Self;

    /// Without the lowest `N` bits, rounded down.
    fn right<const N: i32>(self) -> Self;

    /// [`right`](Self::right) of a sum without a sign.
    fn part<const N: i32>(self) -> Self;

    fn within(self, least: Self, most: Self) -> Self;

    /// The sum of four times their factors of 65536ths.
    fn weigh(lanes: [Self; 4], by: [i16; 4]) -> Self;

    /// The sum of eight times their factors, without the lowest `shift` bits, rounded.
    fn weigh_8(lanes: [Self; 8], by: [i16; 8], shift: u32) -> Self;

    /// The sum of eight times their factors of 128ths, rounded, from 0 to 255 as the samples are. The
    /// two factors in the middle are not below 0, and all others together are small.
    fn weigh_bytes(lanes: [Self; 8], by: [i16; 8]) -> Self;

    fn load_bytes(samples: &[u8; 8]) -> Self;

    /// Stores each, 0 or 255 for those beyond.
    fn store_bytes(self, samples: &mut [u8; 8]);

    /// The sum of both times their own factors and `more`, without the lowest `shift` bits, rounded.
    fn blend(lanes: [Self; 2], by: [Self; 2], more: i32, shift: u32) -> Self;

    fn times(self, by: i16) -> Self;

    /// The products without their lowest 16 bits, rounded down.
    fn times_high(self, by: i16) -> Self;

    /// The rows and columns of the four by four values in the first halves swapped, and of those in
    /// the last.
    fn turned_fours(lanes: [Self; 4]) -> [Self; 4];

    fn least(self, other: Self) -> Self;

    fn most(self, other: Self) -> Self;

    /// How much samples move those of `from`: by how far they are, but no more than `strength`, and
    /// less the further they are.
    fn pull(self, from: Self, strength: i16, shift: u32) -> Self;

    /// Two times four samples.
    fn load_halves(low: &[u16; 4], high: &[u16; 4]) -> Self;

    fn store_halves(self, low: &mut [u16; 4], high: &mut [u16; 4]);

    /// `by` places further, up to 7, with the ones that leave it in the second.
    fn moved(self, by: usize) -> [Self; 2];

    /// The last one first.
    fn reversed(self) -> Self;

    /// The four sums of two beside each other, then zeros.
    fn paired(self) -> Self;

    /// Pixels of red, green and blue, from 0 to 255.
    fn rgba(colors: [Self; 3], pixels: &mut [[u8; 4]; 8]);
}

/// Eight sums of 32 bits.
pub(crate) trait Total: Copy {
    type Lane: Copy;

    /// The sums of both times their factors.
    fn of(lanes: [Self::Lane; 2], by: [i16; 2]) -> Self;

    fn plus(self, other: Self) -> Self;

    fn minus(self, other: Self) -> Self;

    fn more(self, by: i32) -> Self;

    /// Without the lowest `shift` bits, rounded down. Those that do not fit are the last that do.
    fn right(self, shift: u32) -> Self::Lane;
}

/// `value` without the lowest `shift` bits, rounded.
#[inline(always)]
pub(crate) fn round(value: i32, shift: u32) -> i32 {
    value.wrapping_add((1 << shift) >> 1) >> shift
}

impl Lane for Long {
    #[inline(always)]
    fn zero() -> Self {
        [0; 8]
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        values
    }

    #[inline(always)]
    fn sum(self, other: Self, most: i32) -> Self {
        array::from_fn(|at| self[at].wrapping_add(other[at]).clamp(-most - 1, most))
    }

    #[inline(always)]
    fn difference(self, other: Self, most: i32) -> Self {
        array::from_fn(|at| self[at].wrapping_sub(other[at]).clamp(-most - 1, most))
    }

    #[inline(always)]
    fn mix<const N: i32>(self, by: i32, other: Self, other_by: i32) -> Self {
        array::from_fn(|at| {
            let part = self[at].wrapping_mul(by);
            round(
                part.wrapping_add(other[at].wrapping_mul(other_by)),
                N as u32,
            )
        })
    }

    #[inline(always)]
    fn mix_4<const N: i32>(lanes: [Self; 4], by: [i32; 4]) -> Self {
        array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            let sum = parts.fold(0_i32, |sum, (lane, by)| {
                sum.wrapping_add(lane[at].wrapping_mul(by))
            });
            round(sum, N as u32)
        })
    }

    #[inline(always)]
    fn round(self, shift: u32, limit: i32) -> Self {
        self.map(|value| round(value, shift).clamp(-limit, limit - 1))
    }

    #[inline(always)]
    fn add_to<const N: i32>(self, samples: &mut [u16; 8], most: u16) {
        for (out, value) in samples.iter_mut().zip(self) {
            *out = (i32::from(*out) + round(value, N as u32)).clamp(0, most.into()) as u16;
        }
    }

    #[inline(always)]
    fn turned(lanes: [Self; 8]) -> [Self; 8] {
        array::from_fn(|row| array::from_fn(|column| lanes[column][row]))
    }
}

impl Lane for Wide {
    #[inline(always)]
    fn zero() -> Self {
        Self([0; 8])
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        Self(values)
    }

    #[inline(always)]
    fn sum(self, other: Self, _: i32) -> Self {
        Self(array::from_fn(|at| self.0[at].wrapping_add(other.0[at])))
    }

    #[inline(always)]
    fn difference(self, other: Self, _: i32) -> Self {
        Self(array::from_fn(|at| self.0[at].wrapping_sub(other.0[at])))
    }

    #[inline(always)]
    fn mix<const N: i32>(self, by: i32, other: Self, other_by: i32) -> Self {
        Self::mix_4::<N>(
            [self, other, Self::zero(), Self::zero()],
            [by, other_by, 0, 0],
        )
    }

    #[inline(always)]
    fn mix_4<const N: i32>(lanes: [Self; 4], by: [i32; 4]) -> Self {
        Self(array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            let sum: i64 = parts
                .map(|(lane, by)| i64::from(lane.0[at]) * i64::from(by))
                .sum();
            ((sum + (1 << N >> 1)) >> N) as i32
        }))
    }

    #[inline(always)]
    fn round(self, shift: u32, limit: i32) -> Self {
        Self(self.0.round(shift, limit))
    }

    #[inline(always)]
    fn add_to<const N: i32>(self, samples: &mut [u16; 8], most: u16) {
        for (out, value) in samples.iter_mut().zip(self.0) {
            let sum = i32::from(*out).saturating_add(round(value, N as u32));
            *out = sum.clamp(0, most.into()) as u16;
        }
    }

    #[inline(always)]
    fn turned(lanes: [Self; 8]) -> [Self; 8] {
        Long::turned(lanes.map(|lane| lane.0)).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What samples are after each step of `T` on the same values.
    fn steps<T: Lane>(values: [[i32; 8]; 8], by: [i32; 4]) -> [[u16; 8]; 8] {
        const MOST: i32 = i16::MAX as i32;
        let lanes = T::turned(values.map(T::new));
        let [a, b, c, d, e, f, g, h] = lanes;
        let done = [
            a.sum(b, MOST),
            a.difference(b, MOST),
            c.mix::<12>(by[0], d, by[1]),
            T::mix_4::<12>([a, b, c, d], by),
            e.round(0, MOST + 1),
            f.round(1, MOST + 1),
            g.round(2, MOST + 1),
            h,
        ];
        // in parts, as samples have fewer bits
        done.map(|lane| {
            let mut out = [128; 8];
            lane.round(3, MOST + 1).add_to::<4>(&mut out, 255);
            out
        })
    }

    /// What sums of `T` give on the same values.
    fn sums<T: Total<Lane: Samples>>(samples: [[u16; 8]; 4], by: [i16; 4]) -> [[u16; 8]; 3] {
        let [a, b, c, d] = samples.map(|samples| T::Lane::load(&samples));
        let first = T::of([a, b], [by[0], by[1]]);
        let second = T::of([c, d], [by[2], by[3]]);
        let done = [
            first.plus(second).more(77).right(7),
            first.minus(second).right(12),
            second.right(16),
        ];
        done.map(|lane| {
            let mut out = [0; 8];
            lane.store(&mut out);
            out
        })
    }

    /// What the steps on samples give on the same ones.
    fn sample_steps<T: Samples>(samples: [[u16; 8]; 4], by: [i16; 4]) -> [[u16; 8]; 44] {
        let [a, b, c, d] = samples.map(|samples| T::load(&samples));
        let meant = a.above(b);
        let sums = [a, b, c, d, a, b, c, d, a, b, c, d, a, b, c, d];
        let sum = sums.into_iter().fold(T::zero(), T::plus);
        let low = T::all(-3);
        let mut pixels = [[0; 4]; 8];
        let within = [a, b, c].map(|x| x.within(T::zero(), T::all(255)));
        T::rgba(within, &mut pixels);
        let halves = |from: usize| {
            let pixels: [u16; 8] = array::from_fn(|at| {
                let [low, high] = [2 * at % 4, 2 * at % 4 + 1].map(|n| pixels[from + at / 2][n]);
                u16::from(low) | u16::from(high) << 8
            });
            T::load(&pixels)
        };
        let half = |samples: &[u16; 8]| [samples[0], samples[1], samples[2], samples[3]];
        let pair = T::load_halves(&half(&samples[0]), &half(&samples[1]));
        let mut halves_out = [[0; 4]; 2];
        let [first, second] = &mut halves_out;
        a.store_halves(first, second);
        let moved: [[T; 2]; 8] = array::from_fn(|by| a.moved(by));
        let [m0, m1, m2, m3, m4, m5, m6, m7] = moved;
        let eight = [a, b, c, d, a, b, c, d];
        let bytes = samples.map(|samples| samples.map(|sample| sample as u8));
        let bytes = [0, 1, 2, 3, 3, 2, 1, 0].map(|at| T::load_bytes(&bytes[at]));
        // as filters have them: most from the two in the middle
        let middle = (by[0] & 127) + 1;
        let small = [
            by[1] >> 11,
            by[2] >> 11,
            by[3] >> 9,
            middle,
            128 - middle,
            -9,
            3,
            0,
        ];
        let mut bytes_out = [0; 8];
        a.minus(b).store_bytes(&mut bytes_out);
        let [t0, t1, t2, t3] = T::turned_fours([a, b, c, d]);
        let factors = [by[0], by[1], by[2], by[3], 5, -7, 128, 3].map(|by| by >> 5);
        let done = [
            a.plus(b),
            a.minus(b),
            a.apart(b),
            meant,
            meant.or(c.above(d)),
            T::all(i16::from(meant.every()) + i16::from(T::all(-1).every())),
            meant.pick(a, d),
            a.minus(b).right::<1>(),
            a.minus(b).right::<3>(),
            sum.part::<4>(),
            a.minus(b).within(low, c),
            T::weigh([a, b, c, d], by),
            halves(0),
            halves(4),
            T::weigh_8(eight, factors, 11),
            T::blend([a, b], [c, d], 5000, 9),
            a.times(-3),
            a.minus(b).times_high(by[0]),
            t0,
            t1,
            t2,
            t3,
            a.least(b),
            a.most(b),
            a.pull(b, 60, 3),
            pair.plus(T::load_halves(first, second)),
            m0[0].plus(m0[1]),
            m1[0],
            m1[1],
            m2[0],
            m2[1],
            m3[0],
            m3[1],
            m4[0].minus(m4[1]),
            m5[0],
            m5[1],
            m6[0],
            m6[1],
            m7[0],
            m7[1],
            a.reversed(),
            a.paired(),
            T::weigh_bytes(bytes, small),
            T::load_bytes(&bytes_out),
        ];
        done.map(|lane| {
            let mut out = [0; 8];
            lane.store(&mut out);
            out
        })
    }

    #[test]
    fn four_is_the_same_with_and_without_a_module_for_the_processor() {
        let mut state = 7_u32;
        for _ in 0..5000 {
            let mut next = |end: u32| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 8) % end) as u16
            };
            let mut chances: [u16; 3] = array::from_fn(|_| 1 + next((1 << 15) - 1));
            chances.sort_unstable();
            let [a, b, c] = chances;
            let cdf = [a, b, c, 1 << 15, next(33)];
            let range = (1 << 15) + u32::from(next(1 << 15));
            let value = u32::from(next(range));
            let adapts = next(4) > 0;
            let (mut own, mut want) = (cdf, cdf);
            let found = four(&mut own, range, value, adapts);
            assert_eq!(found, plain::four(&mut want, range, value, adapts));
            assert_eq!(own, want);
        }
    }

    #[test]
    fn samples_are_the_same_with_and_without_a_module_for_the_processor() {
        let mut state = 7_u32;
        for _ in 0..500 {
            let mut next = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 20) as u16
            };
            let samples = array::from_fn(|_| array::from_fn(|_| next()));
            let by = array::from_fn(|_| (next() << 3).cast_signed() / 2);
            let want = sample_steps::<plain::Short>(samples, by);
            assert_eq!(sample_steps::<Short>(samples, by), want);
            assert_eq!(sums::<Sums>(samples, by), sums::<plain::Sums>(samples, by));
        }
    }

    #[test]
    fn short_and_long_lanes_do_the_same() {
        let mut state = 1_u32;
        let mut next = |most: i32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8).cast_signed() % (most + 1) * if state & 128 == 0 { 1 } else { -1 }
        };
        for most in [40, 900, 12_000, i32::from(i16::MAX)] {
            for _ in 0..200 {
                let values = array::from_fn(|_| array::from_fn(|_| next(most)));
                // what turns values keeps them in range
                let by = array::from_fn(|_| next(1024));
                let want = steps::<Long>(values, by);
                assert_eq!(steps::<Short>(values, by), want);
                assert_eq!(steps::<plain::Short>(values, by), want);
            }
        }
    }
}
