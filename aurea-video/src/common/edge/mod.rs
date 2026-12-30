//! What tells how the edges of blocks are smoothed, and the ways to do it, on lines that cross an edge
//! at once.

mod bytes;
mod short;

use core::array;
use core::ops::Range;

pub(crate) use bytes::Bytes;

/// Samples beside each other along an edge, or what tells which of them are meant: all bits or none.
pub(crate) trait Near: Copy {
    fn zero() -> Self;

    /// How far samples are from each other.
    fn apart(self, other: Self) -> Self;

    /// Which ones are above those of `other`.
    fn above(self, other: Self) -> Self;

    fn or(self, other: Self) -> Self;

    /// Whether all are meant.
    fn every(self) -> bool;

    /// The samples of `yes` that are meant, and the others of `no`.
    fn pick(self, yes: Self, no: Self) -> Self;

    /// Twice `across` and half of `beside`.
    fn far(across: Self, beside: Self) -> Self;

    /// Moves the two samples at an edge together, by those beside them too where it is `uneven`. Where it
    /// is not, those beside move as well.
    fn closer(beside: [Self; 4], uneven: Self, depth: u8) -> [Self; 4];

    /// The means of samples around each of the inner ones, `R` on each side and itself twice, with
    /// `SHIFT` for how many that are.
    fn smooth<const N: usize, const R: usize, const SHIFT: i32>(near: &[Self; N]) -> [Self; N];
}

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

/// How much samples may differ, for each place along an edge.
pub(crate) struct Limits<L> {
    /// Beside each other.
    near: L,
    /// Across the edge.
    edge: L,
    /// Where they are not smoothed further.
    high: L,
    /// Where they are flat.
    flat: L,
    depth: u8,
}

/// Where samples differ so much that the edge is from the picture.
#[inline(always)]
pub(crate) fn is_kept<L: Near, const N: usize>(
    near: &[L; N],
    sides: usize,
    limits: &Limits<L>,
) -> L {
    let [b, a, x, y] = beside(near);
    let far = L::far(a.apart(x), b.apart(y));
    (1..sides).fold(far.above(limits.edge), |kept, at| {
        let before = near[N / 2 - at].apart(near[N / 2 - at - 1]);
        let after = near[N / 2 + at].apart(near[N / 2 + at - 1]);
        kept.or(before.above(limits.near))
            .or(after.above(limits.near))
    })
}

/// Where samples, by how far they are from the edge, are not like the one at it.
#[inline(always)]
pub(crate) fn is_steep<L: Near, const N: usize>(
    near: &[L; N],
    places: Range<usize>,
    limits: &Limits<L>,
) -> L {
    let [_, a, x, _] = beside(near);
    places.fold(L::zero(), |steep, at| {
        let before = near[N / 2 - 1 - at].apart(a);
        let after = near[N / 2 + at].apart(x);
        steep
            .or(before.above(limits.flat))
            .or(after.above(limits.flat))
    })
}

/// The two samples before the edge and those after it.
#[inline(always)]
fn beside<L: Copy, const N: usize>(near: &[L; N]) -> [L; 4] {
    array::from_fn(|at| near[N / 2 - 2 + at])
}

/// Moves the two samples beside the edge together, and the next ones where all are alike.
#[inline(always)]
pub(crate) fn narrow<L: Near, const N: usize>(near: &mut [L; N], limits: &Limits<L>) {
    let [b, a, x, y] = beside(near);
    let uneven = b.apart(a).above(limits.high);
    let uneven = uneven.or(y.apart(x).above(limits.high));
    let done = L::closer([b, a, x, y], uneven, limits.depth);
    near[N / 2 - 2..N / 2 + 2].copy_from_slice(&done);
}

/// See [`Near::smooth`].
#[inline(always)]
pub(crate) fn smooth<L: Near, const N: usize, const R: usize, const SHIFT: i32>(
    near: &[L; N],
) -> [L; N] {
    L::smooth::<N, R, SHIFT>(near)
}
