//! Samples of a reference at places between them (7.11.3.3 to 7.11.3.5 of the specification).

use core::slice::{Iter, IterMut};

use super::super::header::FrameSize;
use super::super::picture::Plane;
use super::super::tables::{BENT, BETWEEN};
use super::warp::{Matrix, Shear};
use crate::Error;

/// Bits below 1 of a [`Scale`].
const PRECISION: u32 = 14;
/// Bits below a sample that places have.
const PLACE: u32 = 10;
const TAPS: usize = 8;
/// Samples before the one a filter is for.
const BEFORE: i32 = 3;
/// Most samples across and down of what is made, and rows it takes from a reference of twice the
/// size.
pub(super) const SIDE: usize = 128;
const ROWS: usize = 2 * SIDE + TAPS;

/// Rows of [`SIDE`] values.
pub(super) fn lines<T>(values: &[T]) -> Iter<'_, [T; SIDE]> {
    values.as_chunks().0.iter()
}

pub(super) fn lines_mut<T>(values: &mut [T]) -> IterMut<'_, [T; SIDE]> {
    values.as_chunks_mut().0.iter_mut()
}

/// How much larger a reference is than the frame, across and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct Scale {
    across: i32,
    down: i32,
}

impl Scale {
    const SAME: Self = Self {
        across: 1 << PRECISION,
        down: 1 << PRECISION,
    };

    /// `None` when they are as large.
    pub(in super::super) fn new(
        size: FrameSize,
        reference: FrameSize,
    ) -> Result<Option<Self>, Error> {
        let scale = |own: u32, other: u32| {
            if 2 * own < other || own > 16 * other {
                return Err(Error::Damaged);
            }
            let scale = ((u64::from(other) << PRECISION) + u64::from(own / 2)) / u64::from(own);
            Ok(scale as i32)
        };
        let scale = Self {
            across: scale(size.coded_width, reference.width)?,
            down: scale(size.height, reference.height)?,
        };
        Ok((scale != Self::SAME).then_some(scale))
    }
}

/// How values are rounded after they are filtered across, then down.
#[derive(Clone, Copy)]
pub(super) struct Rounding {
    across: u32,
    down: u32,
    /// Bits below a sample that are left.
    pub(super) rest: u32,
}

impl Rounding {
    /// Of a block with `two` references or one, of so many bits.
    pub(super) fn new(two: bool, depth: u8) -> Self {
        let across = if depth == 12 { 5 } else { 3 };
        let down = if two { 7 } else { 14 - across };
        Self {
            across,
            down,
            rest: 14 - across - down,
        }
    }
}

/// Where a block is and how it moved, in one direction.
#[derive(Clone, Copy)]
pub(super) struct Side {
    pub(super) at: usize,
    pub(super) len: usize,
    /// In eighths of a sample of luma.
    pub(super) by: i16,
    /// How much less samples the plane has, as a power of two.
    pub(super) shift: u8,
    pub(super) filter: u8,
}

impl Side {
    /// The place of the first sample, and how far it is to the next.
    fn start(&self, scale: i32) -> (i32, i32) {
        const HALF: i64 = 8;
        let at = ((self.at as i64) << 4) + i64::from((2 * i32::from(self.by)) >> self.shift);
        let start = (at + HALF) * i64::from(scale) - (HALF << PRECISION);
        let round =
            |value: i64, shift: u32| value.signum() * ((value.abs() + (1 << (shift - 1))) >> shift);
        let start = round(start, PRECISION + 4 - PLACE) + 32;
        (start as i32, round(scale.into(), PRECISION - PLACE) as i32)
    }

    fn taps(&self) -> &'static [[i16; TAPS]; 16] {
        let filter = match (self.len, self.filter) {
            (..=4, 0 | 2) => 4,
            (..=4, 1) => 5,
            (_, filter) => filter,
        };
        &BETWEEN[usize::from(filter)]
    }
}

/// The 16th of a sample a place is after one.
fn part(place: i32) -> usize {
    (place >> (PLACE - 4) & 15) as usize
}

/// A plane of a reference, as far as it is shown.
#[derive(Clone, Copy)]
pub(in super::super) struct Source<'a> {
    pub(in super::super) plane: &'a Plane,
    pub(in super::super) width: usize,
    pub(in super::super) height: usize,
}

impl Source<'_> {
    /// `len` samples of a row. Those beyond an edge are as the one at it.
    #[inline]
    fn row<'b>(&'b self, x: i32, y: i32, room: &'b mut [u16]) -> &'b [u16] {
        let len = room.len();
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        let whole = self.plane.row(0, y, self.width);
        if let Some(row) = usize::try_from(x).ok().and_then(|x| whole.get(x..x + len)) {
            return row;
        }
        let last = self.width as i32 - 1;
        for (out, x) in room.iter_mut().zip(x..) {
            *out = whole[x.clamp(0, last) as usize];
        }
        room
    }
}

/// Room that a block takes after it is filtered across.
pub(super) const MIDDLE: usize = ROWS * SIDE;

/// Makes the samples of a block, rows of `SIDE`. `middle` has room for [`MIDDLE`] values.
pub(super) fn sample(
    source: Source<'_>,
    (across, down): (Side, Side),
    scale: Option<Scale>,
    rounding: Rounding,
    middle: &mut [i16],
    out: &mut [i32],
) {
    let factors = scale.unwrap_or(Scale::SAME);
    let (x, step) = across.start(factors.across);
    let (y, step_down) = down.start(factors.down);
    let first = (x >> PLACE) - BEFORE;
    let top = (y >> PLACE) - BEFORE;
    let y = y & ((1 << PLACE) - 1);
    let rows = (((down.len as i32 - 1) * step_down + y) >> PLACE) as usize + TAPS;
    let taps = across.taps();
    let width = across.len;
    let mut room = [0; ROWS + 1];
    let middles = lines_mut(middle).take(rows);
    if scale.is_none() {
        let taps = &taps[part(x)];
        for (y, out) in (top..).zip(middles) {
            let row = source.row(first, y, &mut room[..width + TAPS - 1]);
            let lines = [0, 1, 2, 3, 4, 5, 6, 7].map(|at| &row[at..at + width]);
            weigh(lines, taps, rounding.across, &mut out[..width]);
        }
    } else {
        let x = x & ((1 << PLACE) - 1);
        let len = (((width as i32 - 1) * step + x) >> PLACE) as usize + TAPS;
        for (y, out) in (top..).zip(middles) {
            let row = source.row(first, y, &mut room[..len]);
            for (at, out) in out[..width].iter_mut().enumerate() {
                let place = x + at as i32 * step;
                let near = &row[(place >> PLACE) as usize..][..TAPS];
                let sum = near.iter().zip(&taps[part(place)]);
                let sum: i32 = sum
                    .map(|(&near, &tap)| i32::from(near) * i32::from(tap))
                    .sum();
                *out = round(sum, rounding.across) as i16;
            }
        }
    }
    let taps = down.taps();
    for (at, out) in lines_mut(out).take(down.len).enumerate() {
        let place = y + at as i32 * step_down;
        let from = &middle[(place >> PLACE) as usize * SIDE..];
        let lines = [0, 1, 2, 3, 4, 5, 6, 7].map(|row| &from[row * SIDE..][..width]);
        weigh(lines, &taps[part(place)], rounding.down, &mut out[..width]);
    }
}

/// Eight lines weighed by the taps, without the lowest `shift` bits.
#[inline]
fn weigh<T, R>(lines: [&[T]; TAPS], taps: &[i16; TAPS], shift: u32, out: &mut [R])
where
    T: Copy + Into<i32>,
    R: Value,
{
    let len = out.len();
    let [a, b, c, d, e, f, g, h] = lines.map(|line| &line[..len]);
    let taps = taps.map(i32::from);
    for (at, out) in out.iter_mut().enumerate() {
        let sum = a[at].into() * taps[0]
            + b[at].into() * taps[1]
            + c[at].into() * taps[2]
            + d[at].into() * taps[3]
            + e[at].into() * taps[4]
            + f[at].into() * taps[5]
            + g[at].into() * taps[6]
            + h[at].into() * taps[7];
        *out = R::from_sum(round(sum, shift));
    }
}

/// What filtered values are kept as.
trait Value {
    fn from_sum(sum: i32) -> Self;
}

impl Value for i16 {
    #[inline(always)]
    fn from_sum(sum: i32) -> Self {
        sum as Self
    }
}

impl Value for i32 {
    #[inline(always)]
    fn from_sum(sum: i32) -> Self {
        sum
    }
}

#[inline(always)]
fn round(value: i32, shift: u32) -> i32 {
    (value + ((1 << shift) >> 1)) >> shift
}

/// Makes the samples of a block that turns or stretches, 8 by 8 at a time.
pub(super) fn bend(
    source: Source<'_>,
    (across, down): (Side, Side),
    (matrix, shear): (&Matrix, Shear),
    rounding: Rounding,
    out: &mut [i32],
) {
    const WARP: u32 = super::super::header::PRECISION;
    const HALF: i64 = 4;
    let [first, second, a, b, c, d] = matrix.map(i64::from);
    for y in (0..down.len).step_by(8) {
        for x in (0..across.len).step_by(8) {
            let from_x = ((across.at + x) as i64 + HALF) << across.shift;
            let from_y = ((down.at + y) as i64 + HALF) << down.shift;
            let to_x = (a * from_x + b * from_y + first) >> across.shift;
            let to_y = (c * from_x + d * from_y + second) >> down.shift;
            let split = |place: i64| {
                let whole = (place >> WARP).clamp(-(1 << 20), 1 << 20);
                (whole as i32, (place & ((1 << WARP) - 1)) as i32)
            };
            let (place_x, part_x) = split(to_x);
            let (place_y, part_y) = split(to_y);
            let mut middle = [[0_i32; 8]; 15];
            for (row, middle) in (-7..).zip(&mut middle) {
                let mut room = [0; 15];
                let near = source.row(place_x - 7, place_y + row, &mut room);
                let start = part_x + shear.rows[1] * row;
                for ((at, near), out) in (-4..).zip(near.windows(TAPS)).zip(middle) {
                    let taps = bent(start + shear.rows[0] * at);
                    let sum = near.iter().zip(taps);
                    let sum: i32 = sum
                        .map(|(&near, &tap)| i32::from(near) * i32::from(tap))
                        .sum();
                    *out = round(sum, rounding.across);
                }
            }
            for row in 0..8 {
                let start = part_y + shear.columns[1] * (row as i32 - 4);
                let out = &mut out[(y + row) * SIDE + x..][..8];
                for (at, out) in out.iter_mut().enumerate() {
                    let taps = bent(start + shear.columns[0] * (at as i32 - 4));
                    let near = middle[row..].iter().map(|line| line[at]);
                    let sum: i32 = near
                        .zip(taps)
                        .map(|(near, &tap)| near * i32::from(tap))
                        .sum();
                    *out = round(sum, rounding.down);
                }
            }
        }
    }
}

/// The taps for a part of a sample.
fn bent(part: i32) -> &'static [i16; TAPS] {
    const STEP: u32 = 10;
    &BENT[(round(part, STEP) + 64).clamp(0, 192) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_vectors_copy_and_edges_go_on() {
        let mut plane = Plane::new(16, 16).unwrap();
        for (at, sample) in plane.samples.iter_mut().enumerate() {
            *sample = at as u16;
        }
        let source = Source {
            plane: &plane,
            width: 16,
            height: 16,
        };
        let side = |at, by| Side {
            at,
            len: 8,
            by,
            shift: 0,
            filter: 0,
        };
        let mut middle = [0; MIDDLE];
        let mut out = [0; 8 * SIDE];
        let rounding = Rounding::new(false, 8);
        let ways = (side(8, 16), side(0, -8));
        sample(source, ways, None, rounding, &mut middle, &mut out);
        assert_eq!(out[..8], [10, 11, 12, 13, 14, 15, 15, 15]);
        assert_eq!(out[SIDE..SIDE + 2], [10, 11]);
        assert_eq!(out[2 * SIDE..2 * SIDE + 2], [26, 27]);
        assert_eq!(rounding.rest, 0);
        assert_eq!(Rounding::new(true, 12).rest, 2);
    }
}
