//! For processors without a module of their own.

use core::array;

use super::{Found, Lane, Samples, Total, round};
use crate::av1::symbols::{adapt, find};

pub(crate) type Short = [i16; 8];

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
    fn mix<const N: i32>(self, by: i32, other: Self, other_by: i32) -> Self {
        array::from_fn(|at| {
            let sum = i32::from(self[at]) * by + i32::from(other[at]) * other_by;
            round(sum, N as u32) as i16
        })
    }

    #[inline(always)]
    fn mix_4<const N: i32>(lanes: [Self; 4], by: [i32; 4]) -> Self {
        array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            round(
                parts.map(|(lane, by)| i32::from(lane[at]) * by).sum(),
                N as u32,
            ) as i16
        })
    }

    #[inline(always)]
    fn round(self, shift: u32, _: i32) -> Self {
        self.map(|value| round(value.into(), shift) as i16)
    }

    #[inline(always)]
    fn add_to<const N: i32>(self, samples: &mut [u16; 8], most: u16) {
        for (out, value) in samples.iter_mut().zip(self) {
            *out = (i32::from(*out) + round(value.into(), N as u32)).clamp(0, most.into()) as u16;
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
    fn weigh_8(lanes: [Self; 8], by: [i16; 8], shift: u32) -> Self {
        array::from_fn(|at| {
            let parts = lanes.iter().zip(by);
            let sum = parts.map(|(lane, by)| i32::from(lane[at]) * i32::from(by));
            round(sum.sum(), shift).clamp(i16::MIN.into(), i16::MAX.into()) as i16
        })
    }

    #[inline(always)]
    fn weigh_bytes(lanes: [Self; 8], by: [i16; 8]) -> Self {
        Self::weigh_8(lanes, by, 7).map(|value| value.clamp(0, 255))
    }

    #[inline(always)]
    fn load_bytes(samples: &[u8; 8]) -> Self {
        <Self as Samples>::load(&samples.map(u16::from))
    }

    #[inline(always)]
    fn store_bytes(self, samples: &mut [u8; 8]) {
        let mut all = [0; 8];
        self.store(&mut all);
        *samples = all.map(|sample| sample.cast_signed().clamp(0, 255) as u8);
    }

    #[inline(always)]
    fn blend([a, b]: [Self; 2], [by_a, by_b]: [Self; 2], more: i32, shift: u32) -> Self {
        array::from_fn(|at| {
            let first = i32::from(a[at]) * i32::from(by_a[at]);
            let sum = first + i32::from(b[at]) * i32::from(by_b[at]) + more;
            round(sum, shift).clamp(i16::MIN.into(), i16::MAX.into()) as i16
        })
    }

    #[inline(always)]
    fn times(self, by: i16) -> Self {
        self.map(|value| value.wrapping_mul(by))
    }

    #[inline(always)]
    fn times_high(self, by: i16) -> Self {
        self.map(|value| ((i32::from(value) * i32::from(by)) >> 16) as i16)
    }

    #[inline(always)]
    fn turned_fours(lanes: [Self; 4]) -> [Self; 4] {
        array::from_fn(|row| array::from_fn(|at| lanes[at % 4][at / 4 * 4 + row]))
    }

    #[inline(always)]
    fn least(self, other: Self) -> Self {
        array::from_fn(|at| self[at].min(other[at]))
    }

    #[inline(always)]
    fn most(self, other: Self) -> Self {
        array::from_fn(|at| self[at].max(other[at]))
    }

    #[inline(always)]
    fn pull(self, from: Self, strength: i16, shift: u32) -> Self {
        array::from_fn(|at| {
            let by = self[at] - from[at];
            let size = by.abs();
            (strength - (size >> shift)).max(0).min(size) * by.signum()
        })
    }

    #[inline(always)]
    fn load_halves(low: &[u16; 4], high: &[u16; 4]) -> Self {
        array::from_fn(|at| if at < 4 { low[at] } else { high[at - 4] }.cast_signed())
    }

    #[inline(always)]
    fn store_halves(self, low: &mut [u16; 4], high: &mut [u16; 4]) {
        *low = array::from_fn(|at| self[at].cast_unsigned());
        *high = array::from_fn(|at| self[4 + at].cast_unsigned());
    }

    #[inline(always)]
    fn moved(self, by: usize) -> [Self; 2] {
        let mut whole = [0; 16];
        whole[by..by + 8].copy_from_slice(&self);
        [0, 8].map(|half| array::from_fn(|at| whole[half + at]))
    }

    #[inline(always)]
    fn reversed(self) -> Self {
        array::from_fn(|at| self[7 - at])
    }

    #[inline(always)]
    fn paired(self) -> Self {
        array::from_fn(|at| {
            if at < 4 {
                self[2 * at].wrapping_add(self[2 * at + 1])
            } else {
                0
            }
        })
    }

    #[inline(always)]
    fn rgba([red, green, blue]: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        for (at, pixel) in pixels.iter_mut().enumerate() {
            *pixel = [red[at] as u8, green[at] as u8, blue[at] as u8, 255];
        }
    }
}

pub(crate) type Sums = [i32; 8];

impl Total for Sums {
    type Lane = Short;

    #[inline(always)]
    fn of([a, b]: [Short; 2], by: [i16; 2]) -> Self {
        let by = by.map(i32::from);
        array::from_fn(|at| (i32::from(a[at]) * by[0]).wrapping_add(i32::from(b[at]) * by[1]))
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
    fn more(self, by: i32) -> Self {
        self.map(|value| value.wrapping_add(by))
    }

    #[inline(always)]
    fn right(self, shift: u32) -> Short {
        self.map(|value| (value >> shift).clamp(i16::MIN.into(), i16::MAX.into()) as i16)
    }
}

/// Finds which of four values with the statistics `cdf` is at `value` of the range.
pub(crate) fn four(cdf: &mut [u16; 5], range: u32, value: u32, adapts: bool) -> Found {
    let found = find(cdf, &mut [0; 5], range, value);
    if adapts {
        adapt(cdf, found.symbol);
    }
    found
}
