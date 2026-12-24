//! For processors without a module of their own.

use core::array;

use super::super::symbols::{adapt, find};
use super::{Found, Lane, Samples, round};

pub(in super::super) type Short = [i16; 8];

impl Lane for Short {
    #[inline(always)]
    fn zero() -> Self {
        [0; 8]
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        values.map(|value| value as i16)
    }

    #[inline(always)]
    fn sum(self, other: Self, _: i32) -> Self {
        array::from_fn(|at| self[at].saturating_add(other[at]))
    }

    #[inline(always)]
    fn difference(self, other: Self, _: i32) -> Self {
        array::from_fn(|at| self[at].saturating_sub(other[at]))
    }

    #[inline(always)]
    fn mix(self, by: i32, other: Self, other_by: i32) -> Self {
        array::from_fn(|at| {
            let sum = i32::from(self[at]) * by + i32::from(other[at]) * other_by;
            round(sum, 12) as i16
        })
    }

    #[inline(always)]
    fn mix_4(lanes: [Self; 4], by: [i32; 4]) -> Self {
        array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            round(parts.map(|(lane, by)| i32::from(lane[at]) * by).sum(), 12) as i16
        })
    }

    #[inline(always)]
    fn round(self, shift: u32, _: i32) -> Self {
        self.map(|value| round(value.into(), shift) as i16)
    }

    #[inline(always)]
    fn add_to(self, samples: &mut [u16; 8], most: u16) {
        for (out, value) in samples.iter_mut().zip(self) {
            *out = (i32::from(*out) + round(value.into(), 4)).clamp(0, most.into()) as u16;
        }
    }

    #[inline(always)]
    fn turned(lanes: [Self; 8]) -> [Self; 8] {
        array::from_fn(|row| array::from_fn(|column| lanes[column][row]))
    }
}

/// All bits or none.
#[inline(always)]
fn mask(is_meant: bool) -> i16 {
    if is_meant { -1 } else { 0 }
}

impl Samples for Short {
    #[inline(always)]
    fn load(samples: &[u16; 8]) -> Self {
        samples.map(u16::cast_signed)
    }

    #[inline(always)]
    fn store(self, samples: &mut [u16; 8]) {
        *samples = self.map(i16::cast_unsigned);
    }

    #[inline(always)]
    fn all(value: i16) -> Self {
        [value; 8]
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        array::from_fn(|at| self[at].wrapping_add(other[at]))
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        array::from_fn(|at| self[at].wrapping_sub(other[at]))
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        self.minus(other).map(i16::wrapping_abs)
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        array::from_fn(|at| mask(self[at] > other[at]))
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        array::from_fn(|at| self[at] | other[at])
    }

    #[inline(always)]
    fn every(self) -> bool {
        self == [-1; 8]
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        array::from_fn(|at| self[at] & yes[at] | !self[at] & no[at])
    }

    #[inline(always)]
    fn right<const N: i32>(self) -> Self {
        self.map(|value| value >> N)
    }

    #[inline(always)]
    fn part<const N: i32>(self) -> Self {
        self.map(|value| (value.cast_unsigned() >> N).cast_signed())
    }

    #[inline(always)]
    fn within(self, least: Self, most: Self) -> Self {
        array::from_fn(|at| self[at].max(least[at]).min(most[at]))
    }

    #[inline(always)]
    fn weigh(lanes: [Self; 4], by: [i16; 4]) -> Self {
        array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            let sum = parts.map(|(lane, by)| i32::from(lane[at]) * i32::from(by));
            round(sum.sum(), 16) as i16
        })
    }

    #[inline(always)]
    fn rgba([red, green, blue]: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        for (at, pixel) in pixels.iter_mut().enumerate() {
            *pixel = [red[at] as u8, green[at] as u8, blue[at] as u8, 255];
        }
    }
}

/// Finds which of four values with the statistics `cdf` is at `value` of the range.
pub(in super::super) fn four(cdf: &mut [u16; 5], range: u32, value: u32, adapts: bool) -> Found {
    let found = find(cdf, &mut [0; 5], range, value);
    if adapts {
        adapt(cdf, found.symbol);
    }
    found
}
