//! Turns macroblocks into samples.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::take;

use super::cell::beside::{CORNER, RIGHT, TOP};
use super::cell::{Cell, Kind};
use super::inter::{self, Mix, ROOM, Room};
use super::intra::{self, CHROMA_NEEDS, Has, WHOLE_NEEDS, is_possible};
use super::levels::{Blocks, Queue, parts};
use super::macroblock::place;
use super::picture::Motion;
use super::slice::Part;
use super::transform::{self, Spot};
use super::unit::Slice;
use crate::Error;
use crate::common::block::{Look, Source, Vector};
use crate::common::layout::Chroma;
use crate::common::sample::Sample;
use crate::frame::Planes;

/// Rows of macroblocks of each plane, and how many samples are from one row to the next.
pub(super) type Rows<'a, S> = [(&'a mut [S], usize); 3];

/// Paints the macroblocks of a slice.
pub(super) struct Painter<'a, S> {
    slice: &'a Slice,
    queue: &'a Queue,
    /// The references of each list.
    references: [Vec<Arc<Planes<S>>>; 2],
    /// The row of macroblocks that it paints from.
    first: usize,
    room: Room<S>,
}

/// A macroblock and where it goes.
#[derive(Clone, Copy)]
pub(super) struct Target<'a> {
    pub(super) cell: &'a Cell,
    pub(super) motion: &'a Motion,
    pub(super) column: usize,
    pub(super) row: usize,
}

/// A part of a macroblock that comes from one place, in blocks of 4 by 4 samples.
#[derive(Clone, Copy)]
struct Area {
    column: usize,
    row: usize,
    width: usize,
    height: usize,
}

impl<'a, S: Sample> Painter<'a, S> {
    pub(super) fn new((slice, queue): (&'a Slice, &'a Queue), first: usize) -> Result<Self, Error> {
        let planes = |list: usize| -> Result<Vec<_>, Error> {
            let list = slice.lists[list].iter();
            list.map(|reference| {
                S::planes(&reference.kept.picture)
                    .cloned()
                    .ok_or(Error::Damaged)
            })
            .collect()
        };
        Ok(Self {
            slice,
            queue,
            references: [planes(0)?, planes(1)?],
            first,
            room: Room::new(),
        })
    }

    fn depth(&self, plane: usize) -> u8 {
        let sequence = &self.slice.sequence;
        if plane == 0 {
            sequence.depth
        } else {
            sequence.chroma_depth
        }
    }

    /// How many samples a macroblock has in a plane.
    fn size(&self, plane: usize) -> (usize, usize) {
        let shifts = self.shifts(plane);
        (16 >> shifts.0, 16 >> shifts.1)
    }

    fn shifts(&self, plane: usize) -> (u8, u8) {
        if plane == 0 {
            (0, 0)
        } else {
            self.slice.sequence.chroma.shifts()
        }
    }

    fn spot(&self, target: Target<'_>, plane: usize, stride: usize) -> Spot {
        let place = (target.column, target.row - self.first);
        Spot::of(place, target.cell.is_field, self.size(plane), stride)
    }

    /// Paints a macroblock.
    pub(super) fn paint(&mut self, out: &mut Rows<'_, S>, target: Target<'_>) -> Result<(), Error> {
        let slice = self.slice;
        let cell = target.cell;
        let mut blocks = Blocks::new(&self.queue.words, cell.queue);
        let chroma = slice.sequence.chroma;
        if cell.kind == Kind::Raw {
            self.raw(out, target, blocks);
            return Ok(());
        }
        if cell.kind == Kind::Inter {
            self.inter(out, target);
        }
        let planes = if chroma == Chroma::Whole { 3 } else { 1 };
        for (plane, (samples, stride)) in out.iter_mut().enumerate().take(planes) {
            let spot = self.spot(target, plane, *stride);
            let depth = self.depth(plane);
            match cell.kind {
                Kind::Small | Kind::Large => near(samples, spot, plane, cell, &mut blocks, depth),
                Kind::Whole => {
                    let mode = cell.modes[0];
                    if !is_possible(WHOLE_NEEDS[usize::from(mode)], cell.beside) {
                        return Err(Error::Damaged);
                    }
                    intra::whole(samples, spot, mode, cell.beside, depth);
                    if cell.is_lossless && mode < 2 {
                        let area = (16, 4);
                        trail(samples, spot, area, 16 * plane, mode == 1, &mut blocks);
                    } else {
                        add_blocks(samples, spot, plane, cell, &mut blocks, depth);
                    }
                }
                _ => add_blocks(samples, spot, plane, cell, &mut blocks, depth),
            }
        }
        if chroma.is_apart() {
            self.chroma(out, target, blocks)?;
        }
        Ok(())
    }

    fn chroma(
        &self,
        out: &mut Rows<'_, S>,
        target: Target<'_>,
        mut blocks: Blocks<'_>,
    ) -> Result<(), Error> {
        let cell = target.cell;
        let depth = self.depth(1);
        let mode = cell.chroma_mode;
        let is_intra = cell.is_intra();
        if is_intra && !is_possible(CHROMA_NEEDS[usize::from(mode)], cell.beside) {
            return Err(Error::Damaged);
        }
        for (plane, (samples, stride)) in out.iter_mut().enumerate().skip(1) {
            let spot = self.spot(target, plane, *stride);
            let rows = self.size(plane).1;
            if is_intra {
                intra::chroma(samples, spot, rows, (mode, cell.beside), depth);
                if cell.is_lossless && matches!(mode, 1 | 2) {
                    let area = (8, rows / 4);
                    trail(samples, spot, area, 16 * plane, mode == 1, &mut blocks);
                    continue;
                }
            }
            for number in 0..rows / 2 {
                if let Some(words) = blocks.take(16 * plane + number) {
                    let spot = spot.moved(number % 2 * 4, number / 2 * 4);
                    if cell.is_lossless {
                        add_plain::<_, 4>(samples, spot, words, Trail::None);
                    } else {
                        transform::add::<_, 4, 16>(samples, spot, words, depth);
                    }
                }
            }
        }
        Ok(())
    }

    /// Samples that are stored as they are.
    fn raw(&self, out: &mut Rows<'_, S>, target: Target<'_>, blocks: Blocks<'_>) {
        let mut words = blocks.raw().iter();
        let chroma = self.slice.sequence.chroma;
        let planes = if chroma == Chroma::None { 1 } else { 3 };
        for (plane, (samples, stride)) in out.iter_mut().enumerate().take(planes) {
            let spot = self.spot(target, plane, *stride);
            let (width, height) = self.size(plane);
            for row in samples[spot.at..].chunks_mut(spot.stride).take(height) {
                for (sample, &word) in row[..width].iter_mut().zip(&mut words) {
                    *sample = S::of(word as i32);
                }
            }
        }
    }

    fn inter(&mut self, out: &mut Rows<'_, S>, target: Target<'_>) {
        let (areas, count) = areas(target.motion);
        let planes = if self.slice.sequence.chroma == Chroma::None {
            1
        } else {
            3
        };
        for (plane, (samples, stride)) in out.iter_mut().enumerate().take(planes) {
            let spot = self.spot(target, plane, *stride);
            for area in &areas[..count] {
                self.area(samples, spot, plane, target, *area);
            }
        }
    }

    /// Predicts an area of a plane.
    fn area(
        &mut self,
        samples: &mut [S],
        spot: Spot,
        plane: usize,
        target: Target<'_>,
        area: Area,
    ) {
        let shifts = self.shifts(plane);
        let (x, y) = ((4 * area.column) >> shifts.0, (4 * area.row) >> shifts.1);
        let spot = spot.moved(x, y);
        let part = area.row / 2 * 2 + area.column / 2;
        let numbers = [0, 1].map(|list| usize::try_from(target.motion.refs[list][part]).ok());
        let split = self.split(target);
        let depth = self.depth(plane);
        let look = Look {
            x: x as i32,
            y: y as i32,
            across: 0,
            down: 0,
            width: (4 * area.width) >> shifts.0,
            height: (4 * area.height) >> shifts.1,
        };
        let at = 4 * area.row + area.column;
        match numbers {
            [Some(first), Some(second)] => {
                let mut both = take(&mut self.room.both);
                for (list, out) in both.iter_mut().enumerate() {
                    let vector = target.motion.vectors[list][at];
                    let from = (list, [first, second][list], split);
                    self.predict(from, plane, (look, vector), target, (out, ROOM));
                }
                self.room.both = both;
                let mix = self.mix([first, second], split, plane);
                inter::mix_both(&self.room, look, (samples, spot), mix, depth);
            }
            [Some(number), None] | [None, Some(number)] => {
                let list = usize::from(numbers[0].is_none());
                let vector = target.motion.vectors[list][at];
                let from = (list, number, split);
                self.predict(from, plane, (look, vector), target, (samples, spot));
                if let Some(mix) = self.mix_one(list, number, split, plane) {
                    inter::weigh(look, (samples, spot), mix, depth);
                }
            }
            [None, None] => {}
        }
    }

    /// The field a macroblock is of, in a frame.
    fn split(&self, target: Target<'_>) -> Option<Part> {
        let is_split = self.slice.shape.mixed && target.cell.is_field;
        is_split.then(|| Part::field(target.row % 2))
    }

    /// Predicts an area from one reference.
    fn predict(
        &mut self,
        (list, number, split): (usize, usize, Option<Part>),
        plane: usize,
        (look, vector): (Look, Vector),
        target: Target<'_>,
        out: (&mut [S], Spot),
    ) {
        let planes = &self.references[list][if split.is_some() { number / 2 } else { number }];
        let part = self.slice.part_of(list, number, split);
        let (samples, stride) = planes.plane(plane);
        let (width, height) = self.size(plane);
        let shape = self.slice.shape;
        let size = (width * shape.columns, height * shape.rows);
        let mut from = Source {
            samples,
            stride,
            size,
            depth: self.depth(plane),
        };
        let mut row = target.row;
        if part.is_field() {
            from.samples = &samples[usize::from(part == Part::Bottom) * stride..];
            from.stride = 2 * stride;
            from.size.1 = height * shape.rows / 2;
            row /= 2;
        }
        let shifts = self.shifts(plane);
        let mut down = i32::from(vector.y);
        if plane > 0 && shifts.1 == 1 && part.is_field() {
            // samples of chroma are between those of luma, and not in the same way in both fields
            let own = Part::field(target.row % 2);
            down += match (part, own) {
                (Part::Bottom, Part::Top) => -2,
                (Part::Top, Part::Bottom) => 2,
                _ => 0,
            };
        }
        let across = i32::from(vector.x);
        // eighths of samples of chroma
        let place = |value: i32, shift: u8, is_luma: bool| {
            let bits = 2 + u32::from(shift);
            let part = (value & ((1 << bits) - 1)) as usize;
            (
                value >> bits,
                if is_luma || shift == 1 {
                    part
                } else {
                    2 * part
                },
            )
        };
        let is_luma = plane == 0 || shifts == (0, 0);
        let (x, across) = place(across, shifts.0, is_luma);
        let (y, down) = place(down, shifts.1, is_luma);
        let look = Look {
            x: look.x + x + (width * target.column) as i32,
            y: look.y + y + (height * row) as i32,
            across,
            down,
            ..look
        };
        if is_luma {
            inter::luma(from, look, out, &mut self.room);
        } else {
            inter::chroma(from, look, out, &mut self.room);
        }
    }

    /// How predictions from two references are put together, if not evenly.
    fn mix(&self, numbers: [usize; 2], split: Option<Part>, plane: usize) -> Option<Mix> {
        if let Some(weighing) = &self.slice.header.weighing {
            let [first, second] = [0, 1].map(|list| {
                let number = if split.is_some() {
                    numbers[list] / 2
                } else {
                    numbers[list]
                };
                weighing.lists[list][number]
            });
            return Some(Mix {
                by: [first.by[plane], second.by[plane]],
                more: (first.more[plane] + second.more[plane] + 1) >> 1,
                shift: weighing.shifts[plane.min(1)],
            });
        }
        let by = self.slice.pair_weights(numbers, split)?;
        Some(Mix {
            by,
            more: 0,
            shift: 5,
        })
    }

    fn mix_one(
        &self,
        list: usize,
        number: usize,
        split: Option<Part>,
        plane: usize,
    ) -> Option<Mix> {
        let weighing = self.slice.header.weighing.as_ref()?;
        let number = if split.is_some() { number / 2 } else { number };
        let weights = weighing.lists[list][number];
        let shift = weighing.shifts[plane.min(1)];
        let (by, more) = (weights.by[plane], weights.more[plane]);
        (by != 1 << shift || more != 0).then_some(Mix {
            by: [by, 0],
            more,
            shift,
        })
    }
}

/// The largest areas that come from one place.
fn areas(motion: &Motion) -> ([Area; 16], usize) {
    let whole = Area {
        column: 0,
        row: 0,
        width: 4,
        height: 4,
    };
    let mut areas = [whole; 16];
    let is_even = |list: usize| {
        let (vectors, refs) = (&motion.vectors[list], &motion.refs[list]);
        *refs == [refs[0]; 4] && *vectors == [vectors[0]; 16]
    };
    if is_even(0) && is_even(1) {
        return (areas, 1);
    }
    let mut count = 0;
    for part in 0..4 {
        let (column, row) = (part % 2 * 2, part / 2 * 2);
        let first = 4 * row + column;
        let is_even = motion.vectors.iter().all(|vectors| {
            [1, 4, 5]
                .iter()
                .all(|at| vectors[first + at] == vectors[first])
        });
        let side = if is_even { 2 } else { 1 };
        for at in 0..4 / (side * side) {
            areas[count] = Area {
                column: column + at % 2,
                row: row + at / 2,
                width: side,
                height: side,
            };
            count += 1;
        }
    }
    (areas, count)
}

/// Predicts blocks from the samples beside them, each after the ones before it are done.
fn near<S: Sample>(
    samples: &mut [S],
    spot: Spot,
    plane: usize,
    cell: &Cell,
    blocks: &mut Blocks<'_>,
    depth: u8,
) {
    let side = if cell.is_large { 2 } else { 1 };
    for number in (0..16).step_by(side * side) {
        let (column, row) = place(number);
        let has = has(cell.beside, number, side);
        let mode = cell.modes[4 * row + column];
        let spot = spot.moved(4 * column, 4 * row);
        let words = blocks.take(16 * plane + number);
        if cell.is_large {
            intra::block::<_, 8>(samples, spot, mode, has, depth);
            if let Some(words) = words {
                add::<_, 8, 64>(samples, spot, words, (cell, mode), depth);
            }
        } else {
            intra::block::<_, 4>(samples, spot, mode, has, depth);
            if let Some(words) = words {
                add::<_, 4, 16>(samples, spot, words, (cell, mode), depth);
            }
        }
    }
}

/// Which samples there are beside a block of `side` by `side` 4 by 4.
fn has(beside: u8, number: usize, side: usize) -> Has {
    let (column, row) = place(number);
    let is_top = beside & TOP != 0;
    let right = match (row, column + side) {
        (0, 4) => beside & RIGHT != 0,
        (0, _) => is_top,
        (_, 4) => false,
        // done before it
        _ if side == 2 => true,
        _ => !matches!(number, 3 | 7 | 11 | 13),
    };
    Has {
        left: column > 0 || beside >> row & 1 == 1 && (side == 1 || beside >> (row + 1) & 1 == 1),
        top: row > 0 || is_top,
        right,
        corner: match (row, column) {
            (0, 0) => beside & CORNER != 0,
            (0, _) => is_top,
            (_, 0) => beside >> (row - 1) & 1 == 1,
            _ => true,
        },
    }
}

fn add_blocks<S: Sample>(
    samples: &mut [S],
    spot: Spot,
    plane: usize,
    cell: &Cell,
    blocks: &mut Blocks<'_>,
    depth: u8,
) {
    /// None that goes on from samples.
    const NO_MODE: u8 = u8::MAX;
    let step = if cell.is_large { 4 } else { 1 };
    for number in (0..16).step_by(step) {
        let Some(words) = blocks.take(16 * plane + number) else {
            continue;
        };
        let (column, row) = place(number);
        let spot = spot.moved(4 * column, 4 * row);
        if cell.is_large {
            add::<_, 8, 64>(samples, spot, words, (cell, NO_MODE), depth);
        } else {
            add::<_, 4, 16>(samples, spot, words, (cell, NO_MODE), depth);
        }
    }
}

#[inline(always)]
fn add<S: Sample, const N: usize, const AREA: usize>(
    samples: &mut [S],
    spot: Spot,
    words: &[u32],
    (cell, mode): (&Cell, u8),
    depth: u8,
) {
    if cell.is_lossless {
        let trail = match mode {
            0 => Trail::Down,
            1 => Trail::Across,
            _ => Trail::None,
        };
        add_plain::<_, N>(samples, spot, words, trail);
    } else {
        transform::add::<_, N, AREA>(samples, spot, words, depth);
    }
}

/// Whether differences are from the sample before.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trail {
    None,
    Down,
    Across,
}

/// Adds differences that are stored as they are.
fn add_plain<S: Sample, const N: usize>(
    samples: &mut [S],
    spot: Spot,
    words: &[u32],
    trail: Trail,
) {
    let mut block = [[0; N]; N];
    for &word in words {
        let (at, value) = parts(word);
        block[at / N % N][at % N] = value;
    }
    for y in 0..N {
        for x in 0..N {
            block[y][x] += match trail {
                Trail::Down if y > 0 => block[y - 1][x],
                Trail::Across if x > 0 => block[y][x - 1],
                _ => 0,
            };
        }
    }
    for (row, line) in samples[spot.at..].chunks_mut(spot.stride).zip(block) {
        for (sample, value) in row.iter_mut().zip(line) {
            *sample = S::of(sample.value() + value);
        }
    }
}

/// The same for a macroblock of `width` samples and `rows` rows of blocks, whose differences go on
/// from one block to the next.
fn trail<S: Sample>(
    samples: &mut [S],
    spot: Spot,
    (width, rows): (usize, usize),
    first: usize,
    is_across: bool,
    blocks: &mut Blocks<'_>,
) {
    let mut whole = [[0; 16]; 16];
    for number in 0..width / 4 * rows {
        let (column, row) = if width == 16 {
            place(number)
        } else {
            (number % 2, number / 2)
        };
        for &word in blocks.take(first + number).unwrap_or_default() {
            let (at, value) = parts(word);
            whole[4 * row + at / 4 % 4][4 * column + at % 4] = value;
        }
    }
    for y in 0..4 * rows {
        for x in 0..width {
            whole[y][x] += match (is_across, x, y) {
                (true, 1.., _) => whole[y][x - 1],
                (false, _, 1..) => whole[y - 1][x],
                _ => 0,
            };
        }
    }
    let rows = samples[spot.at..].chunks_mut(spot.stride).take(4 * rows);
    for (row, line) in rows.zip(whole) {
        for (sample, value) in row[..width].iter_mut().zip(line) {
            *sample = S::of(sample.value() + value);
        }
    }
}
