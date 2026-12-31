//! Samples of a reference at places between them (7.11.3.3 to 7.11.3.5 of the specification).

use core::slice::{Iter, IterMut};

use super::super::header::FrameSize;
use super::super::planes::Stored;
use super::super::tables::{BENT, BETWEEN};
use super::warp::{Matrix, Shear};
use crate::Error;
use crate::common::block::{self, Look};
use crate::common::deep::{self, Cut, Rows};
use crate::common::lane::{Lane, Samples, Short};
use crate::common::picture::Plane;
use crate::common::sample::Sample;
use crate::common::weigh::Lines;

/// Bits below 1 of a [`Scale`].
const PRECISION: u32 = 14;
/// Bits below a sample that places have.
const PLACE: u32 = 10;
const TAPS: usize = 8;
/// Values that go together.
pub(super) const LANE: usize = 8;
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
    /// What values are less than they should be, so that 16 bits are enough.
    pub(super) bias: i16,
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
            bias: if two { 1 << 13 } else { 0 },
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
pub(in super::super) struct Source<'a, S> {
    pub(in super::super) plane: &'a Plane<S>,
    pub(in super::super) width: usize,
    pub(in super::super) height: usize,
}

impl<S: Sample> Source<'_, S> {
    /// `len` samples of a row. Those beyond an edge are as the one at it.
    #[inline]
    fn row<'b>(&'b self, x: i32, y: i32, room: &'b mut [S]) -> &'b [S] {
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

/// The most rows and columns that are read for a block of the size of its reference.
const REACH: usize = SIDE + TAPS;

/// Room that a block takes after it is filtered across, and that for samples outside its reference.
pub(super) const MIDDLE: usize = ROWS * SIDE;
pub(super) const EDGE: usize = REACH * REACH;

/// Eight values of a row from `at` on.
#[inline(always)]
pub(super) fn load(row: &[u16], at: usize) -> Short {
    row[at..].first_chunk().map_or(Short::zero(), Short::load)
}

#[inline(always)]
pub(super) fn store(lane: Short, row: &mut [u16], at: usize) {
    if let Some(row) = row[at..].first_chunk_mut() {
        lane.store(row);
    }
}

/// Makes the samples of a block, rows of `SIDE` that are filled up to a multiple of 8. There is room
/// for [`MIDDLE`] values and [`EDGE`] samples.
pub(super) fn sample<S: Stored>(
    source: Source<'_, S>,
    ways: (Side, Side),
    scale: Option<Scale>,
    rounding: Rounding,
    (middle, edge): (&mut [u16], &mut [S]),
    out: &mut [u16],
) {
    if let Some(scale) = scale {
        return stretch(source, ways, scale, rounding, middle, out);
    }
    let (across, down) = ways;
    let (x, _) = across.start(Scale::SAME.across);
    let (y, _) = down.start(Scale::SAME.down);
    let look = Look {
        x: x >> PLACE,
        y: y >> PLACE,
        across: part(x),
        down: part(y),
        width: across.len,
        height: down.len,
    };
    let from = block::Source {
        samples: &source.plane.samples,
        stride: source.plane.stride,
        size: (source.width, source.height),
        depth: 0,
    };
    let around = (BEFORE as usize, TAPS - 1 - BEFORE as usize);
    let (samples, stride) = from.around(look, around, (edge, REACH));
    let from = |rows: usize, columns: usize| Lines {
        samples: &samples[rows * stride + columns..],
        stride,
        step: 1,
    };
    let (own, before) = (down.len, BEFORE as usize);
    let taps = &across.taps()[look.across];
    if look.down == 0 {
        let mut out = rows(out, across.len, own);
        if look.across == 0 {
            widen(from(before, before), rounding, &mut out);
        } else {
            rounding.across(from(before, 0), taps, &mut out);
        }
        return finish(out, rounding);
    }
    let mut between = rows(middle, across.len, own + TAPS - 1);
    if look.across == 0 {
        widen(from(0, before), rounding, &mut between);
    } else {
        rounding.across(from(0, 0), taps, &mut between);
    }
    let lines = Lines {
        samples: middle,
        stride: SIDE,
        step: SIDE,
    };
    let last = Cut {
        more: 1 << (rounding.down - 1),
        shift: rounding.down,
    };
    weigh(
        lines,
        &down.taps()[look.down],
        last,
        &mut rows(out, across.len, own),
    );
}

fn rows(values: &mut [u16], width: usize, height: usize) -> Rows<'_> {
    Rows {
        values,
        stride: SIDE,
        width,
        height,
    }
}

impl Rounding {
    /// Filters samples across.
    fn across<S: Stored>(self, lines: Lines<'_, S>, taps: &[i16; TAPS], out: &mut Rows<'_>) {
        let out = Rows {
            values: out.values,
            ..*out
        };
        let cut = (self.across, self.bias);
        // most have none for the farthest
        if let [0, taps @ .., 0] = taps {
            let lines = Lines {
                samples: &lines.samples[lines.step..],
                ..lines
            };
            S::filter(lines, *taps, cut, out);
        } else {
            S::filter(lines, *taps, cut, out);
        }
    }
}

/// The sums of eight values times their taps.
fn weigh(lines: Lines<'_, u16>, taps: &[i16; TAPS], cut: Cut, out: &mut Rows<'_>) {
    let out = Rows {
        values: out.values,
        ..*out
    };
    // most have none for the farthest
    if let [0, taps @ .., 0] = taps {
        let lines = Lines {
            samples: &lines.samples[lines.step..],
            ..lines
        };
        deep::raise(lines, *taps, cut, out);
    } else {
        deep::raise(lines, *taps, cut, out);
    }
}

/// Samples as if they were filtered across.
fn widen<S: Sample>(lines: Lines<'_, S>, rounding: Rounding, out: &mut Rows<'_>) {
    let (factor, bias) = (1 << (7 - rounding.across), Short::all(rounding.bias));
    let from = lines.samples.chunks(lines.stride);
    let width = out.width;
    for (out, from) in out.values.chunks_mut(out.stride).take(out.height).zip(from) {
        for at in (0..width).step_by(LANE) {
            let lane = from[at..].first_chunk().map_or(Short::zero(), S::load);
            store(lane.times(factor).minus(bias), out, at);
        }
    }
}

/// Rounds rows that are not filtered down.
fn finish(out: Rows<'_>, rounding: Rounding) {
    let shift = rounding.down - 7;
    if shift == 0 {
        return;
    }
    for row in out.values.chunks_mut(out.stride).take(out.height) {
        for at in (0..out.width).step_by(LANE) {
            store(load(row, at).round(shift, 1 << 15), row, at);
        }
    }
}

/// Filters eight rows that are `SIDE` apart to one.
fn filter_down(from: &[u16], taps: &[i16; TAPS], shift: u32, out: &mut [u16]) {
    let width = out.len();
    let rows = [0, 1, 2, 3, 4, 5, 6, 7].map(|row| &from[row * SIDE..][..width]);
    for at in (0..width).step_by(LANE) {
        let near = rows.map(|row| load(row, at));
        store(Short::weigh_8(near, *taps, shift), out, at);
    }
}

/// [`sample`] of a reference of another size.
fn stretch<S: Sample>(
    source: Source<'_, S>,
    (across, down): (Side, Side),
    scale: Scale,
    rounding: Rounding,
    middle: &mut [u16],
    out: &mut [u16],
) {
    const PART: i32 = (1 << PLACE) - 1;
    let (x, step) = across.start(scale.across);
    let (y, step_down) = down.start(scale.down);
    let first = (x >> PLACE) - BEFORE;
    let top = (y >> PLACE) - BEFORE;
    let (x, y) = (x & PART, y & PART);
    let end = |len: usize, step: i32, start: i32| {
        (((len as i32 - 1) * step + start) >> PLACE) as usize + TAPS
    };
    let len = end(across.len, step, x);
    let rows = end(down.len, step_down, y);
    let taps = across.taps();
    let mut room = [S::default(); ROWS + 1];
    for (y, out) in (top..).zip(lines_mut(middle).take(rows)) {
        let row = source.row(first, y, &mut room[..len]);
        for (at, out) in out[..across.len].iter_mut().enumerate() {
            let place = x + at as i32 * step;
            let near = &row[(place >> PLACE) as usize..][..TAPS];
            let sum = near.iter().zip(&taps[part(place)]);
            let sum: i32 = sum.map(|(&near, &tap)| near.value() * i32::from(tap)).sum();
            *out = kept(round(sum, rounding.across), rounding.bias);
        }
    }
    let taps = down.taps();
    let width = across.len.next_multiple_of(LANE);
    for (at, out) in lines_mut(out).take(down.len).enumerate() {
        let place = y + at as i32 * step_down;
        let from = &middle[(place >> PLACE) as usize * SIDE..];
        filter_down(from, &taps[part(place)], rounding.down, &mut out[..width]);
    }
}

/// A value of 16 bits with a sign, as [`Short`] stores it.
#[inline(always)]
fn kept(value: i32, bias: i16) -> u16 {
    (value - i32::from(bias)) as u16
}

#[inline(always)]
fn round(value: i32, shift: u32) -> i32 {
    (value + ((1 << shift) >> 1)) >> shift
}

/// Makes the samples of a block that turns or stretches, 8 by 8 at a time.
pub(super) fn bend<S: Sample>(
    source: Source<'_, S>,
    (across, down): (Side, Side),
    (matrix, shear): (&Matrix, Shear),
    rounding: Rounding,
    out: &mut [u16],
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
            // each column together
            let mut middle = [[0_i16; 15]; 8];
            for (at_row, row) in (-7..8).enumerate() {
                let mut room = [S::default(); 15];
                let samples = source.row(place_x - 7, place_y + row, &mut room);
                let mut near = [0_i16; 15];
                for (near, sample) in near.iter_mut().zip(samples) {
                    *near = sample.value() as i16;
                }
                let start = part_x + shear.rows[1] * row;
                for ((at, near), out) in (-4..).zip(near.windows(TAPS)).zip(&mut middle) {
                    let near = near.first_chunk().unwrap_or(&[0; TAPS]);
                    let taps = bent(start + shear.rows[0] * at);
                    out[at_row] = round(sum(near, taps), rounding.across) as i16;
                }
            }
            for row in 0..8 {
                let start = part_y + shear.columns[1] * (row as i32 - 4);
                let out = &mut out[(y + row) * SIDE + x..][..8];
                for ((at, out), column) in (-4..).zip(out).zip(&middle) {
                    let near = column[row..].first_chunk().unwrap_or(&[0; TAPS]);
                    let taps = bent(start + shear.columns[0] * at);
                    *out = kept(round(sum(near, taps), rounding.down), rounding.bias);
                }
            }
        }
    }
}

/// The sum of values times their taps.
#[inline(always)]
fn sum(near: &[i16; TAPS], taps: &[i16; TAPS]) -> i32 {
    let products = near.iter().zip(taps);
    products
        .map(|(&near, &tap)| i32::from(near) * i32::from(tap))
        .sum()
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
            *sample = at as u8;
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
        let (mut middle, mut edge) = ([0; MIDDLE], [0; EDGE]);
        let mut out = [0; 8 * SIDE];
        let rounding = Rounding::new(false, 8);
        let ways = (side(8, 16), side(0, -8));
        let room = (&mut middle[..], &mut edge[..]);
        sample(source, ways, None, rounding, room, &mut out);
        assert_eq!(out[..8], [10, 11, 12, 13, 14, 15, 15, 15]);
        assert_eq!(out[SIDE..SIDE + 2], [10, 11]);
        assert_eq!(out[2 * SIDE..2 * SIDE + 2], [26, 27]);
        assert_eq!(rounding.rest, 0);
        assert_eq!(Rounding::new(true, 12).rest, 2);
    }
}
