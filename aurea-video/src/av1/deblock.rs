//! Smooths the edges of transforms (7.14 of the specification).

use alloc::vec::Vec;
use core::array;
use core::ops::Range;

use super::frame::{Cell, Frame, Settings};
use super::sizes::Transform;
use crate::Error;
use crate::common::crew::each;
use crate::common::grid::Grid;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::picture::Rows;

/// The direction edges are crossed in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Across,
    Down,
}

/// Filters every plane, all vertical edges before the horizontal ones.
pub(super) fn deblock(settings: &Settings, frame: &mut Frame) -> Result<(), Error> {
    let levels = settings.header.filter.levels;
    if levels[..2] == [0; 2] {
        return Ok(());
    }
    let sharpness = settings.header.filter.sharpness;
    let depth = settings.sequence.depth;
    let threads = settings.threads;
    let mut planes = Vec::new();
    for (at, plane) in frame.planes.iter_mut().enumerate() {
        if at > 0 && levels[at + 1] == 0 {
            continue;
        }
        let edges = Edges {
            settings,
            cells: &frame.cells,
            transforms: &frame.transforms[usize::from(at > 0)],
            plane: at,
            shifts: settings.shifts(at),
            limits: array::from_fn(|level| limits(level as u8, sharpness, depth)),
        };
        // whole transforms in each part
        let part = edges.units().1.div_ceil(threads).next_multiple_of(16);
        planes.push((edges, plane, part));
    }
    let mut jobs = Vec::new();
    for (edges, plane, part) in &mut planes {
        let rows = plane.cut(4 * *part, 4 * *part).into_iter();
        jobs.extend(rows.map(|rows| (&*edges, rows, *part)));
    }
    each(jobs, threads, |(edges, mut rows, part)| {
        edges.filter(&mut rows, part);
        Ok(())
    })?;
    // the edges between the parts
    let jobs = planes.iter_mut().collect();
    each(jobs, threads, |(edges, plane, part)| {
        let (columns, rows) = edges.units();
        let mut all = plane.whole();
        for row in (*part..rows).step_by(*part) {
            edges.filter_row(&mut all, row, columns);
        }
        Ok(())
    })?;
    Ok(())
}

struct Edges<'a> {
    settings: &'a Settings,
    cells: &'a Grid<Cell>,
    transforms: &'a Grid<Transform>,
    plane: usize,
    shifts: (u8, u8),
    /// Of each level.
    limits: [[u16; 3]; 64],
}

/// How much samples may differ beside each other, across the edge, and where they are not smoothed
/// further.
fn limits(level: u8, sharpness: u8, depth: u8) -> [u16; 3] {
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

/// An edge 4 samples long.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Edge {
    reach: Reach,
    level: u8,
}

/// The samples on each side that an edge is filtered by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Two,
    /// Of chroma.
    Three,
    Four,
    Seven,
}

impl Edges<'_> {
    /// How many units start in the picture.
    fn units(&self) -> (usize, usize) {
        let size = self.settings.header.size;
        let units = |side: u32, shift: u8| side.div_ceil(4 << shift) as usize;
        (
            units(size.coded_width, self.shifts.0),
            units(size.height, self.shifts.1),
        )
    }

    /// Filters `count` rows of units, but for the edge above them. Edges of one direction are so far
    /// apart that their order does not matter.
    fn filter(&self, plane: &mut Rows<'_>, count: usize) {
        let first = plane.first / 4;
        let (columns, rows) = self.units();
        let end = rows.min(first + count);
        for row in (first..end).step_by(2) {
            self.filter_rows(plane, row..end.min(row + 2), columns);
        }
        for row in first + 1..end {
            self.filter_row(plane, row, columns);
        }
    }

    /// Filters the vertical edges of one or two rows of units, from the left to the right.
    fn filter_rows(&self, plane: &mut Rows<'_>, rows: Range<usize>, columns: usize) {
        // where the next edge of each row is
        let mut next = [columns; 2];
        next[..rows.len()].fill(0);
        loop {
            let column = next[0].min(next[1]);
            if column >= columns {
                return;
            }
            let mut edges = [None; 2];
            for (at, next) in next.iter_mut().enumerate() {
                if *next == column {
                    let place = (column, rows.start + at);
                    edges[at] = self.edge(place, Way::Across);
                    *next += self.transforms.at(place.0, place.1).columns();
                }
            }
            self.filter_two(
                plane,
                Way::Across,
                [(column, rows.start), (column, rows.start + 1)],
                edges,
            );
        }
    }

    /// Filters the horizontal edges above a row of units.
    fn filter_row(&self, plane: &mut Rows<'_>, row: usize, columns: usize) {
        for column in (0..columns).step_by(2) {
            let places = [(column, row), (column + 1, row)];
            let edge = |place: (usize, usize)| {
                let is_inside = place.0 < columns;
                is_inside.then(|| self.edge(place, Way::Down)).flatten()
            };
            self.filter_two(plane, Way::Down, places, places.map(edge));
        }
    }

    /// Filters two edges in a line, at once when they are alike.
    fn filter_two(
        &self,
        plane: &mut Rows<'_>,
        way: Way,
        places: [(usize, usize); 2],
        edges: [Option<Edge>; 2],
    ) {
        if let [Some(first), Some(second)] = edges
            && first.reach == second.reach
        {
            let levels = [first.level, second.level];
            self.filter_edge(plane, way, places[0], first.reach, &levels);
            return;
        }
        for (place, edge) in places.into_iter().zip(edges) {
            if let Some(edge) = edge {
                self.filter_edge(plane, way, place, edge.reach, &[edge.level]);
            }
        }
    }

    /// The edge before a unit, when there is one to filter.
    fn edge(&self, (column, row): (usize, usize), way: Way) -> Option<Edge> {
        let transform = *self.transforms.at(column, row);
        let before = match way {
            Way::Across => (column.checked_sub(1)?, row),
            Way::Down if !row.is_multiple_of(transform.rows()) => return None,
            Way::Down => (column, row.checked_sub(1)?),
        };
        if !self.is_filtered((column, row), way) {
            return None;
        }
        let mut level = self.level((column, row), way);
        if level == 0 {
            level = self.level(before, way);
        }
        if level == 0 {
            return None;
        }
        let other = self.transforms.at(before.0, before.1);
        let size = match way {
            Way::Across => transform.across.min(other.across),
            Way::Down => transform.down.min(other.down),
        };
        let reach = match (size, self.plane) {
            (0, _) => Reach::Two,
            (_, 1..) => Reach::Three,
            (1, _) => Reach::Four,
            _ => Reach::Seven,
        };
        Some(Edge { reach, level })
    }

    /// Filters an edge that is 4 samples long for each of `levels`.
    fn filter_edge(
        &self,
        plane: &mut Rows<'_>,
        way: Way,
        (column, row): (usize, usize),
        reach: Reach,
        levels: &[u8],
    ) {
        let level = |at: usize| usize::from(levels[at / 4 % levels.len()]);
        let limit = |of: usize| Short::load(&array::from_fn(|at| self.limits[level(at)][of]));
        let depth = self.settings.sequence.depth;
        let limits = Limits {
            near: limit(0),
            edge: limit(1),
            high: limit(2),
            flat: Short::all(1 << (depth - 8)),
            depth,
        };
        let mut line = Line {
            stride: plane.stride,
            at: (4 * row - plane.first) * plane.stride + 4 * column,
            samples: &mut *plane.samples,
            count: 4 * levels.len(),
        };
        match (reach, way) {
            (Reach::Seven, Way::Across) => line.across::<16>(reach, &limits),
            (Reach::Seven, Way::Down) => line.down::<14>(reach, &limits),
            (_, Way::Across) => line.across::<8>(reach, &limits),
            (Reach::Four, Way::Down) => line.down::<8>(reach, &limits),
            (Reach::Three, Way::Down) => line.down::<6>(reach, &limits),
            (Reach::Two, Way::Down) => line.down::<4>(reach, &limits),
        }
    }

    /// The block a unit is in, the last one for chroma that several share.
    fn cell(&self, (column, row): (usize, usize)) -> &Cell {
        let last = |at: usize, shift: u8| at << shift | usize::from(shift);
        let (column, row) = (last(column, self.shifts.0), last(row, self.shifts.1));
        self.cells.at(column, row)
    }

    /// Whether the edge before a unit is filtered: not in a block that is as in another frame.
    fn is_filtered(&self, place: (usize, usize), way: Way) -> bool {
        let cell = self.cell(place);
        let block = cell.block.on_plane(self.shifts);
        !cell.skip
            || cell.references[0] <= 0
            || match way {
                Way::Across => place.0.is_multiple_of(block.columns()),
                Way::Down => place.1.is_multiple_of(block.rows()),
            }
    }

    /// How strongly the edges of a unit are filtered.
    fn level(&self, (column, row): (usize, usize), way: Way) -> u8 {
        let cell = self.cell((column, row));
        let header = &self.settings.header;
        let filter = &header.filter;
        let at = match (self.plane, way) {
            (0, Way::Across) => 0,
            (0, Way::Down) => 1,
            (plane, _) => plane + 1,
        };
        let own = if header.deltas.filter_multi { at } else { 0 };
        let clip = |level: i16| level.clamp(0, 63);
        let level = clip(i16::from(filter.levels[at]) + i16::from(cell.filter[own]));
        let level = clip(level + header.segments.all[usize::from(cell.segment)].filter[at]);
        let mut delta = 0;
        if filter.uses_deltas {
            let reference = cell.references[0];
            delta = i16::from(filter.deltas.references[usize::from(reference.unsigned_abs())]);
            if reference > 0 {
                delta += i16::from(filter.deltas.modes[usize::from(!cell.global)]);
            }
        }
        clip(level + (delta << (level >> 5))) as u8
    }
}

/// How much samples may differ, for each of 8 places along an edge.
struct Limits {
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

/// Up to 8 lines of samples that cross an edge.
struct Line<'a> {
    samples: &'a mut [u16],
    stride: usize,
    /// The first sample after the edge.
    at: usize,
    /// How many there are, 4 or 8.
    count: usize,
}

impl Line<'_> {
    /// Filters a horizontal edge by `N` rows, half of them above.
    #[inline(always)]
    fn down<const N: usize>(&mut self, reach: Reach, limits: &Limits) {
        let first = self.at - N / 2 * self.stride;
        let mut near = array::from_fn(|row| self.load(first + row * self.stride, self.count));
        let changed = filter::<N>(&mut near, reach, limits);
        for row in changed {
            self.store(first + row * self.stride, self.count, near[row]);
        }
    }

    /// Filters a vertical edge by `N` columns, half of them at the left.
    #[inline(always)]
    fn across<const N: usize>(&mut self, reach: Reach, limits: &Limits) {
        let first = self.at - N / 2;
        let mut near = [Short::zero(); N];
        for (part, near) in near.as_chunks_mut().0.iter_mut().enumerate() {
            *near = Short::turned(array::from_fn(|row| {
                // the same ones again when there are fewer
                let row = row % self.count;
                self.load(first + 8 * part + row * self.stride, 8)
            }));
        }
        if filter::<N>(&mut near, reach, limits).is_empty() {
            return;
        }
        for (part, near) in near.as_chunks().0.iter().enumerate() {
            for (row, lane) in Short::turned(*near)
                .into_iter()
                .take(self.count)
                .enumerate()
            {
                self.store(first + 8 * part + row * self.stride, 8, lane);
            }
        }
    }

    #[inline(always)]
    fn load(&self, at: usize, count: usize) -> Short {
        let samples = &self.samples[at..at + count];
        if let Some(samples) = samples.first_chunk() {
            return Short::load(samples);
        }
        // the same ones again
        Short::load(&array::from_fn(|at| samples[at % 4]))
    }

    #[inline(always)]
    fn store(&mut self, at: usize, count: usize, lane: Short) {
        let samples = &mut self.samples[at..at + count];
        if let Some(samples) = samples.first_chunk_mut() {
            return lane.store(samples);
        }
        let mut whole = [0; 8];
        lane.store(&mut whole);
        samples.copy_from_slice(&whole[..4]);
    }
}

/// Filters by `N` samples across an edge. Gives which of them may have changed.
#[inline(always)]
fn filter<const N: usize>(near: &mut [Short; N], reach: Reach, limits: &Limits) -> Range<usize> {
    let middle = N / 2;
    let sides = match reach {
        Reach::Two => 2,
        Reach::Three => 3,
        Reach::Four | Reach::Seven => 4,
    };
    let kept = is_kept(near, sides, limits);
    if kept.every() {
        return 0..0;
    }
    let mut out = *near;
    narrow(&mut out, limits);
    let mut changed = middle - 2..middle + 2;
    let mut blend = |smooth: &[Short; N], steep: Short, places: Range<usize>| {
        for at in places.clone() {
            out[at] = steep.pick(out[at], smooth[at]);
        }
        changed = places;
    };
    let steep = is_steep(near, 1..sides, limits);
    if reach == Reach::Three && !steep.or(kept).every() {
        blend(&smooth_3(near), steep, middle - 2..middle + 2);
    }
    if matches!(reach, Reach::Four | Reach::Seven) && !steep.or(kept).every() {
        blend(&smooth_4(near), steep, middle - 3..middle + 3);
        if reach == Reach::Seven {
            let steep = steep.or(is_steep(near, 4..7, limits));
            if !steep.or(kept).every() {
                blend(&smooth_7(near), steep, middle - 6..middle + 6);
            }
        }
    }
    for at in changed.clone() {
        near[at] = kept.pick(near[at], out[at]);
    }
    changed
}

/// Where samples differ so much that the edge is from the picture.
#[inline(always)]
fn is_kept<const N: usize>(near: &[Short; N], sides: usize, limits: &Limits) -> Short {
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
fn is_steep<const N: usize>(near: &[Short; N], places: Range<usize>, limits: &Limits) -> Short {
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
fn narrow<const N: usize>(near: &mut [Short; N], limits: &Limits) {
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

/// The means of five samples around each of the inner four, those in the middle twice.
#[inline(always)]
fn smooth_3<const N: usize>(near: &[Short; N]) -> [Short; N] {
    let first = N / 2 - 3;
    let sample = |place: usize| near[first + (place.max(1) - 1).min(5)];
    let mut out = *near;
    for at in 0..4 {
        let inner = sample(at + 1).plus(sample(at + 2)).plus(sample(at + 3));
        let sum = inner.plus(inner).plus(sample(at)).plus(sample(at + 4));
        out[first + at + 1] = sum.plus(Short::all(4)).part::<3>();
    }
    out
}

/// The means of seven samples around each of the inner six, itself twice.
#[inline(always)]
fn smooth_4<const N: usize>(near: &[Short; N]) -> [Short; N] {
    let first = N / 2 - 4;
    let sample = |place: usize| near[first + (place.max(2) - 2).min(7)];
    let mut out = *near;
    let mut sum = (1..7).fold(sample(0), |sum, place| sum.plus(sample(place)));
    for at in 0..6 {
        let own = near[first + at + 1];
        out[first + at + 1] = sum.plus(own).plus(Short::all(4)).part::<3>();
        sum = sum.plus(sample(at + 7)).minus(sample(at));
    }
    out
}

/// The means of 13 samples around each of the inner twelve, itself and those beside it twice.
#[inline(always)]
fn smooth_7<const N: usize>(near: &[Short; N]) -> [Short; N] {
    let first = N / 2 - 7;
    let sample = |place: usize| near[first + (place.max(5) - 5).min(13)];
    let mut out = *near;
    let mut sum = (1..13).fold(sample(0), |sum, place| sum.plus(sample(place)));
    for at in 0..12 {
        let own = &near[first + at..][..3];
        let own = own[0].plus(own[1]).plus(own[2]);
        out[first + at + 1] = sum.plus(own).plus(Short::all(8)).part::<4>();
        sum = sum.plus(sample(at + 13)).minus(sample(at));
    }
    out
}
