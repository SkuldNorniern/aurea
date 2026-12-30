//! Eight samples of any depth.

use core::array;

use super::Limits;
use crate::common::lane::{Lane, Samples, Short};

impl Limits<Short> {
    /// With the [`limits`](super::limits) of each place.
    #[inline(always)]
    pub(crate) fn new(at: impl Fn(usize) -> [u16; 3], depth: u8) -> Self {
        let all: [_; 8] = array::from_fn(at);
        let limit = |of: usize| Short::load(&all.map(|limits| limits[of]));
        Self {
            near: limit(0),
            edge: limit(1),
            high: limit(2),
            flat: Short::all(1 << (depth - 8)),
            depth,
        }
    }
}

impl super::Near for Short {
    #[inline(always)]
    fn zero() -> Self {
        <Self as Lane>::zero()
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        Samples::apart(self, other)
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        Samples::above(self, other)
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        Samples::or(self, other)
    }

    #[inline(always)]
    fn every(self) -> bool {
        Samples::every(self)
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        Samples::pick(self, yes, no)
    }

    #[inline(always)]
    fn far(across: Self, beside: Self) -> Self {
        across.plus(across).plus(beside.part::<1>())
    }

    #[inline(always)]
    fn closer([b, a, x, y]: [Self; 4], uneven: Self, depth: u8) -> [Self; 4] {
        let half = 1 << (depth - 1);
        let clip = |value: Self| value.within(Self::all(-half), Self::all(half - 1));
        let sample = |value: Self| value.within(Lane::zero(), Self::all(2 * half - 1));
        let outer = Samples::pick(uneven, clip(b.minus(y)), Lane::zero());
        let by = x.minus(a);
        let by = clip(outer.plus(by).plus(by).plus(by));
        let after = clip(by.plus(Self::all(4))).right::<3>();
        let before = clip(by.plus(Self::all(3))).right::<3>();
        let more = after.plus(Self::all(1)).right::<1>();
        [
            Samples::pick(uneven, b, sample(b.plus(more))),
            sample(a.plus(before)),
            sample(x.minus(after)),
            Samples::pick(uneven, y, sample(y.minus(more))),
        ]
    }

    #[inline(always)]
    fn smooth<const N: usize, const R: usize, const SHIFT: i32>(near: &[Self; N]) -> [Self; N] {
        let first = N / 2 - R - 1;
        let sample = |place: usize| near[first + (place.max(R - 1) + 1 - R).min(2 * R + 1)];
        let mut out = *near;
        let mut sum = (1..=2 * R).fold(sample(0), |sum, place| sum.plus(sample(place)));
        for at in 0..2 * R {
            let own = near[first + at + 1];
            let rounded = sum.plus(own).plus(Self::all(1 << SHIFT >> 1));
            out[first + at + 1] = rounded.part::<SHIFT>();
            sum = sum.plus(sample(at + 2 * R + 1)).minus(sample(at));
        }
        out
    }
}
