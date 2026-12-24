//! For processors without a module of their own.

use core::array;

use super::{Lane, round};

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
