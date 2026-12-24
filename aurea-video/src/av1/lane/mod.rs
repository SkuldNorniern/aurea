//! Eight values that transforms go through together, one of each row or column.

#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
mod aarch64;
#[cfg(any(
    test,
    not(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_arch = "aarch64"
    ))
))]
mod plain;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

use core::array;

/// Values of 16 bits, enough for the transforms of 8-bit samples.
#[cfg(target_arch = "aarch64")]
pub(super) use aarch64::Short;
#[cfg(not(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    target_arch = "aarch64"
)))]
pub(super) use plain::Short;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
pub(super) use x86::Short;

/// Values of 32 bits, for deeper samples.
pub(super) type Long = [i32; 8];

/// The steps of a transform on eight values. Those that do not fit are from a damaged file, and what
/// comes of them is any value.
pub(super) trait Lane: Copy {
    fn zero() -> Self;

    fn new(values: [i32; 8]) -> Self;

    /// Each sum, `most` or one below its negative at the ends.
    fn sum(self, other: Self, most: i32) -> Self;

    fn difference(self, other: Self, most: i32) -> Self;

    /// The sum of both times a factor of 4096ths.
    fn mix(self, by: i32, other: Self, other_by: i32) -> Self;

    /// [`mix`](Self::mix) of four.
    fn mix_4(lanes: [Self; 4], by: [i32; 4]) -> Self;

    /// Without the lowest `shift` bits, rounded, from `-limit` up to below `limit`.
    fn round(self, shift: u32, limit: i32) -> Self;

    /// Adds the values, 16ths, to samples that are `most` at most.
    fn add_to(self, samples: &mut [u16; 8], most: u16);

    /// Rows become columns.
    fn turned(lanes: [Self; 8]) -> [Self; 8];
}

/// `value` without the lowest `shift` bits, rounded.
#[inline(always)]
pub(super) fn round(value: i32, shift: u32) -> i32 {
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
    fn mix(self, by: i32, other: Self, other_by: i32) -> Self {
        array::from_fn(|at| {
            let part = self[at].wrapping_mul(by);
            round(part.wrapping_add(other[at].wrapping_mul(other_by)), 12)
        })
    }

    #[inline(always)]
    fn mix_4(lanes: [Self; 4], by: [i32; 4]) -> Self {
        array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            let sum = parts.fold(0_i32, |sum, (lane, by)| {
                sum.wrapping_add(lane[at].wrapping_mul(by))
            });
            round(sum, 12)
        })
    }

    #[inline(always)]
    fn round(self, shift: u32, limit: i32) -> Self {
        self.map(|value| round(value, shift).clamp(-limit, limit - 1))
    }

    #[inline(always)]
    fn add_to(self, samples: &mut [u16; 8], most: u16) {
        for (out, value) in samples.iter_mut().zip(self) {
            *out = (i32::from(*out) + round(value, 4)).clamp(0, most.into()) as u16;
        }
    }

    #[inline(always)]
    fn turned(lanes: [Self; 8]) -> [Self; 8] {
        array::from_fn(|row| array::from_fn(|column| lanes[column][row]))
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
            c.mix(by[0], d, by[1]),
            T::mix_4([a, b, c, d], by),
            e.round(0, MOST + 1),
            f.round(1, MOST + 1),
            g.round(2, MOST + 1),
            h,
        ];
        // in parts, as samples have fewer bits
        done.map(|lane| {
            let mut out = [128; 8];
            lane.round(3, MOST + 1).add_to(&mut out, 255);
            out
        })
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
