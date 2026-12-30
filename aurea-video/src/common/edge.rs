//! What tells how the edges of blocks are smoothed, and the ways to do it, on eight lines that cross
//! an edge at once.

use core::array;
use core::ops::Range;

use super::lane::{Lane, Samples, Short};

/// How much samples may differ beside each other, across the edge, and where they are not smoothed
/// further.
pub(crate) fn limits(level: u8, sharpness: u8, depth: u8) -> [u16; 3] {
    let shift = match sharpness {
        0 => 0,
        1..=4 => 1,
        _ => 2,
    };
    let most = if sharpness > 0 { 9 - sharpness } else { 63 };
    let near = (level >> shift).clamp(1, most);
    let edge = 2 * (level + 2) + near;
    [near, edge, level >> 4].map(|limit| u16::from(limit) << (depth - 8))
}

/// How much samples may differ, for each of 8 places along an edge.
pub(crate) struct Limits {
    /// Beside each other.
    near: Short,
    /// Across the edge.
    edge: Short,
    /// Where they are not smoothed further.
    high: Short,
    /// Where they are flat.
    flat: Short,
    depth: u8,
}

impl Limits {
    /// With the [`limits`] of each place.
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

/// Where samples differ so much that the edge is from the picture.
#[inline(always)]
pub(crate) fn is_kept<const N: usize>(near: &[Short; N], sides: usize, limits: &Limits) -> Short {
    let [b, a, x, y] = beside(near);
    let across = a.apart(x);
    let far = across.plus(across).plus(b.apart(y).part::<1>());
    (1..sides).fold(far.above(limits.edge), |kept, at| {
        let before = near[N / 2 - at].apart(near[N / 2 - at - 1]);
        let after = near[N / 2 + at].apart(near[N / 2 + at - 1]);
        kept.or(before.above(limits.near))
            .or(after.above(limits.near))
    })
}

/// Where samples, by how far they are from the edge, are not like the one at it.
#[inline(always)]
pub(crate) fn is_steep<const N: usize>(
    near: &[Short; N],
    places: Range<usize>,
    limits: &Limits,
) -> Short {
    let [_, a, x, _] = beside(near);
    places.fold(Short::zero(), |steep, at| {
        let before = near[N / 2 - 1 - at].apart(a);
        let after = near[N / 2 + at].apart(x);
        steep
            .or(before.above(limits.flat))
            .or(after.above(limits.flat))
    })
}

/// The two samples before the edge and those after it.
#[inline(always)]
fn beside<const N: usize>(near: &[Short; N]) -> [Short; 4] {
    array::from_fn(|at| near[N / 2 - 2 + at])
}

/// Moves the two samples beside the edge together, and the next ones where all are alike.
#[inline(always)]
pub(crate) fn narrow<const N: usize>(near: &mut [Short; N], limits: &Limits) {
    let half = 1 << (limits.depth - 1);
    let clip = |value: Short| value.within(Short::all(-half), Short::all(half - 1));
    let sample = |value: Short| value.within(Short::zero(), Short::all(2 * half - 1));
    let [b, a, x, y] = beside(near);
    let uneven = b.apart(a).above(limits.high);
    let uneven = uneven.or(y.apart(x).above(limits.high));
    let outer = uneven.pick(clip(b.minus(y)), Short::zero());
    let by = x.minus(a);
    let by = clip(outer.plus(by).plus(by).plus(by));
    let after = clip(by.plus(Short::all(4))).right::<3>();
    let before = clip(by.plus(Short::all(3))).right::<3>();
    let more = after.plus(Short::all(1)).right::<1>();
    let done = [
        uneven.pick(b, sample(b.plus(more))),
        sample(a.plus(before)),
        sample(x.minus(after)),
        uneven.pick(y, sample(y.minus(more))),
    ];
    near[N / 2 - 2..N / 2 + 2].copy_from_slice(&done);
}

/// The means of samples around each of the inner ones, `R` on each side and itself twice, with `SHIFT`
/// for how many that are.
#[inline(always)]
pub(crate) fn smooth<const N: usize, const R: usize, const SHIFT: i32>(
    near: &[Short; N],
) -> [Short; N] {
    let first = N / 2 - R - 1;
    let sample = |place: usize| near[first + (place.max(R - 1) + 1 - R).min(2 * R + 1)];
    let mut out = *near;
    let mut sum = (1..=2 * R).fold(sample(0), |sum, place| sum.plus(sample(place)));
    for at in 0..2 * R {
        let own = near[first + at + 1];
        let rounded = sum.plus(own).plus(Short::all(1 << SHIFT >> 1));
        out[first + at + 1] = rounded.part::<SHIFT>();
        sum = sum.plus(sample(at + 2 * R + 1)).minus(sample(at));
    }
    out
}
