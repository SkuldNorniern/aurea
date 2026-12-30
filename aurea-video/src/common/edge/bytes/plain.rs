//! For processors without a module of their own.

use core::array;

use crate::common::edge::Near;
use crate::common::lane::{Samples, Short};

#[derive(Clone, Copy)]
pub(crate) struct Bytes([u8; 16]);

impl Bytes {
    #[inline(always)]
    fn with(self, other: Self, by: impl Fn(u8, u8) -> u8) -> Self {
        Self(array::from_fn(|at| by(self.0[at], other.0[at])))
    }

    /// Eight times the one, and eight times the other.
    #[inline(always)]
    pub(crate) fn pair(first: u8, last: u8) -> Self {
        Self(array::from_fn(|at| if at < 8 { first } else { last }))
    }

    /// The samples of both in turns.
    #[inline(always)]
    pub(super) fn of_two(one: [u8; 8], other: [u8; 8]) -> Self {
        Self(array::from_fn(|at| [one, other][at % 2][at / 2]))
    }

    /// The first eight samples and the last.
    #[inline(always)]
    pub(crate) fn two(self) -> [[u8; 8]; 2] {
        [0, 8].map(|from| array::from_fn(|at| self.0[from + at]))
    }

    /// Eight samples and eight zeros.
    #[inline(always)]
    pub(crate) fn low(samples: &[u8; 8]) -> Self {
        Self(array::from_fn(|at| if at < 8 { samples[at] } else { 0 }))
    }

    #[inline(always)]
    pub(crate) fn load(samples: &[u8; 16]) -> Self {
        Self(*samples)
    }

    #[inline(always)]
    pub(crate) fn store(self, samples: &mut [u8; 16]) {
        *samples = self.0;
    }

    /// The samples of both in turns.
    #[inline(always)]
    pub(super) fn mix(self, other: Self) -> [Self; 2] {
        let turns = |from: usize| array::from_fn(|at| [self.0, other.0][at % 2][from + at / 2]);
        [Self(turns(0)), Self(turns(8))]
    }

    #[inline(always)]
    pub(super) fn halves(self) -> [Short; 2] {
        self.two().map(|half| Short::load_bytes(&half))
    }

    #[inline(always)]
    pub(super) fn of_halves(halves: [Short; 2]) -> Self {
        let halves = halves.map(|half| {
            let mut out = [0; 8];
            half.store_bytes(&mut out);
            out
        });
        Self(array::from_fn(|at| halves[at / 8][at % 8]))
    }

    /// The means, rounded up.
    #[inline(always)]
    pub(crate) fn mean(self, other: Self) -> Self {
        self.with(other, |one, other| (one | other) - ((one ^ other) >> 1))
    }

    /// The sums, 255 at most.
    #[inline(always)]
    pub(crate) fn plus(self, other: Self) -> Self {
        self.with(other, u8::saturating_add)
    }

    /// The differences, 0 at least.
    #[inline(always)]
    pub(crate) fn less(self, other: Self) -> Self {
        self.with(other, u8::saturating_sub)
    }

    #[inline(always)]
    pub(crate) fn least(self, other: Self) -> Self {
        self.with(other, u8::min)
    }

    #[inline(always)]
    pub(crate) fn most(self, other: Self) -> Self {
        self.with(other, u8::max)
    }

    /// 1 where one is odd and the other is not.
    #[inline(always)]
    pub(crate) fn odd(self, other: Self) -> Self {
        self.with(other, |one, other| (one ^ other) & 1)
    }

    /// 255 less the samples.
    #[inline(always)]
    pub(crate) fn inverse(self) -> Self {
        Self(self.0.map(|sample| !sample))
    }
}

impl Near for Bytes {
    #[inline(always)]
    fn zero() -> Self {
        Self([0; 16])
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        self.with(other, u8::abs_diff)
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        self.with(other, |one, other| if one > other { u8::MAX } else { 0 })
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        self.with(other, |one, other| one | other)
    }

    #[inline(always)]
    fn every(self) -> bool {
        self.0 == [u8::MAX; 16]
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        Self(array::from_fn(|at| {
            self.0[at] & yes.0[at] | !self.0[at] & no.0[at]
        }))
    }

    #[inline(always)]
    fn far(across: Self, beside: Self) -> Self {
        across.with(beside, |across, beside| {
            across.saturating_add(across).saturating_add(beside / 2)
        })
    }

    #[inline(always)]
    fn closer(beside: [Self; 4], uneven: Self, _: u8) -> [Self; 4] {
        let mut out = beside;
        for at in 0..16 {
            let [b, a, x, y] = beside.map(|lane| (lane.0[at] ^ 0x80).cast_signed());
            let is_uneven = uneven.0[at] != 0;
            let outer = if is_uneven { b.saturating_sub(y) } else { 0 };
            let by = x.saturating_sub(a);
            let by = outer
                .saturating_add(by)
                .saturating_add(by)
                .saturating_add(by);
            let after = by.saturating_add(4) >> 3;
            let before = by.saturating_add(3) >> 3;
            let more = if is_uneven { 0 } else { (after + 1) >> 1 };
            let moved = [
                b.saturating_add(more),
                a.saturating_add(before),
                x.saturating_sub(after),
                y.saturating_sub(more),
            ];
            for (out, value) in out.iter_mut().zip(moved) {
                out.0[at] = value.cast_unsigned() ^ 0x80;
            }
        }
        out
    }

    #[inline(always)]
    fn smooth<const N: usize, const R: usize, const SHIFT: i32>(near: &[Self; N]) -> [Self; N] {
        super::smooth_halves::<_, N, R, SHIFT>(near, Self::halves, Self::of_halves)
    }
}
