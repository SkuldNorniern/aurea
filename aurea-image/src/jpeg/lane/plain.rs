//! For processors without a module of their own.

use core::array;

#[derive(Clone, Copy)]
pub(in super::super) struct Lane([i16; 8]);

impl Lane {
    #[inline(always)]
    pub(in super::super) fn load(values: &[i16; 8]) -> Self {
        Self(*values)
    }

    #[inline(always)]
    pub(in super::super) fn all(value: i16) -> Self {
        Self([value; 8])
    }

    /// The largest or smallest value for sums that do not fit.
    #[inline(always)]
    pub(in super::super) fn sum(self, other: Self) -> Self {
        Self(array::from_fn(|at| self.0[at].saturating_add(other.0[at])))
    }

    #[inline(always)]
    pub(in super::super) fn difference(self, other: Self) -> Self {
        Self(array::from_fn(|at| self.0[at].saturating_sub(other.0[at])))
    }

    /// [`sum`](Self::sum) of what fits.
    #[inline(always)]
    pub(in super::super) fn plus(self, other: Self) -> Self {
        Self(array::from_fn(|at| self.0[at].wrapping_add(other.0[at])))
    }

    #[inline(always)]
    pub(in super::super) fn minus(self, other: Self) -> Self {
        Self(array::from_fn(|at| self.0[at].wrapping_sub(other.0[at])))
    }

    /// `factor` 65536ths, rounded down.
    #[inline(always)]
    pub(in super::super) fn part(self, factor: i16) -> Self {
        let part = |value: i16| (i32::from(value) * i32::from(factor)) >> 16;
        Self(self.0.map(|value| part(value) as i16))
    }

    #[inline(always)]
    pub(in super::super) fn times_4(self) -> Self {
        Self(self.0.map(|value| value << 2))
    }

    /// Rounded down.
    #[inline(always)]
    pub(in super::super) fn sixteenth(self) -> Self {
        Self(self.0.map(|value| value >> 4))
    }

    #[inline(always)]
    pub(in super::super) fn store(self, values: &mut [i16; 8]) {
        *values = self.0;
    }

    /// One of each in turns.
    #[inline(always)]
    pub(in super::super) fn pairs(a: Self, b: Self) -> [Self; 2] {
        [0, 4].map(|half| {
            Self(array::from_fn(|at| {
                let lane = if at % 2 == 0 { a } else { b };
                lane.0[half + at / 2]
            }))
        })
    }

    /// Rows become columns.
    #[inline(always)]
    pub(in super::super) fn turned(lanes: [Self; 8]) -> [Self; 8] {
        array::from_fn(|row| Self(array::from_fn(|at| lanes[at].0[row])))
    }

    /// From 0 to 255.
    #[inline(always)]
    pub(in super::super) fn bytes(self, out: &mut [u8; 8]) {
        *out = self.0.map(|value| value.clamp(0, 255) as u8);
    }

    /// Pixels of red, green and blue.
    #[inline(always)]
    pub(in super::super) fn rgba(colors: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        let [red, green, blue] = colors.map(|color| {
            let mut bytes = [0; 8];
            color.bytes(&mut bytes);
            bytes
        });
        *pixels = array::from_fn(|at| [red[at], green[at], blue[at], 255]);
    }
}
