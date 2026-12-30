//! Smooths the edges of blocks and transforms (8.8 of the specification).

use alloc::vec::Vec;
use core::array;
use core::ops::Range;

use super::block::{Cell, NEAR, NEAREST, NEW};
use super::header::{Feature, Header};
use super::mode::Settings;
use super::sample::Sample;
use crate::Error;
use crate::common::crew::each;
use crate::common::edge::{Bytes, Limits, Near, is_kept, is_steep, limits, narrow};
use crate::common::grid::Grid;
use crate::common::lane::{Lane, Short};
use crate::frame::Planes;

const MAX_LEVEL: i32 = 63;

/// The direction edges are crossed in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Across,
    Down,
}

/// The samples on each side that an edge is filtered by, at most.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    Two,
    Four,
    Eight,
}

#[derive(Clone, Copy)]
struct Edge {
    reach: Reach,
    level: u8,
}

/// Filters every plane.
pub(super) fn deblock<S: Sample>(
    settings: &Settings<'_>,
    rims: &Grid<Rim>,
    planes: &mut Planes<S>,
    threads: usize,
) -> Result<(), Error> {
    let header = settings.header;
    if header.filter.level == 0 {
        return Ok(());
    }
    let edges = |plane: usize| Edges {
        rims,
        shifts: if plane > 0 {
            header.format.shifts
        } else {
            (0, 0)
        },
        chroma: plane > 0,
        columns: settings.columns,
        rows: settings.rows,
        limits: array::from_fn(|level| {
            limits(level as u8, header.filter.sharpness, header.format.depth)
        }),
        depth: header.format.depth,
    };
    let planes = planes.all_mut().into_iter().enumerate();
    let jobs: Vec<_> = planes.map(|(at, plane)| (edges(at), plane)).collect();
    each(jobs, threads, |(edges, (samples, stride))| {
        edges.filter(samples, stride);
        Ok(())
    })?;
    Ok(())
}

/// What tells the edges of a cell.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Rim {
    /// How strongly they are filtered.
    level: u8,
    /// Whether those of transforms are not, as nothing was added to what the block is predicted from.
    still: bool,
    /// Of luma and chroma, as powers of two of 4 samples.
    transforms: [u8; 2],
    /// 4 samples of luma less than the block has, across and down.
    within: [u8; 2],
}

impl Rim {
    pub(super) fn new(cell: &Cell, levels: &Levels, shifts: (u8, u8)) -> Self {
        let moved = matches!(cell.mode, NEAREST | NEAR | NEW);
        let levels = &levels[usize::from(cell.segment)];
        let (across, down) = cell.size.cells();
        Self {
            level: levels[cell.references[0] as usize][usize::from(moved)],
            still: cell.skip && cell.is_inter(),
            transforms: [cell.transform, cell.chroma_transform(shifts)],
            within: [across, down].map(|len| 2 * len as u8 - 1),
        }
    }
}

/// By segment, first reference and whether the block moved.
pub(super) type Levels = [[[u8; 2]; 4]; 8];

pub(super) fn levels(header: &Header) -> Levels {
    array::from_fn(|segment| levels_of(header, segment as u8))
}

/// How strongly the edges of a segment's blocks are filtered, by the first reference and whether the
/// block moved.
fn levels_of(header: &Header, segment: u8) -> [[u8; 2]; 4] {
    let filter = &header.filter;
    let own = i32::from(filter.level);
    let level = match header.segments.feature(segment, Feature::Filter) {
        Some(level) if header.segments.absolute => level,
        Some(by) => own + by,
        None => own,
    };
    let level = level.clamp(0, MAX_LEVEL);
    array::from_fn(|reference| {
        array::from_fn(|mode| {
            if !filter.delta_enabled {
                return level as u8;
            }
            let mut delta = i32::from(filter.reference_deltas[reference]);
            if reference > 0 {
                delta += i32::from(filter.mode_deltas[mode]);
            }
            (level + delta * (1 << (own >> 5))).clamp(0, MAX_LEVEL) as u8
        })
    })
}

/// The edges on a plane.
struct Edges<'a> {
    rims: &'a Grid<Rim>,
    shifts: (u8, u8),
    chroma: bool,
    /// Cells of the picture.
    columns: usize,
    rows: usize,
    /// Of each level.
    limits: [[u16; 3]; 64],
    depth: u8,
}

impl Edges<'_> {
    /// Filters a square of 64 luma samples after the other, first the vertical edges of each.
    fn filter<S: Sample>(&self, samples: &mut [S], stride: usize) {
        // in units of 8 samples of the plane
        let (across, down) = (8 >> self.shifts.0, 8 >> self.shifts.1);
        let columns = self.columns.div_ceil(1 << self.shifts.0);
        let rows = self.rows.div_ceil(1 << self.shifts.1);
        for row in (0..rows).step_by(down) {
            for column in (0..columns).step_by(across) {
                let columns = column..columns.min(column + across);
                let rows = row..rows.min(row + down);
                for way in [Way::Across, Way::Down] {
                    self.filter_square(samples, stride, (columns.clone(), rows.clone()), way);
                }
            }
        }
    }

    fn filter_square<S: Sample>(
        &self,
        samples: &mut [S],
        stride: usize,
        (columns, rows): (Range<usize>, Range<usize>),
        way: Way,
    ) {
        let (first, count) = ((columns.start, rows.start), (columns.len(), rows.len()));
        // the edge before each unit, then the one in it, a line of units after the other
        let mut edges = [[[None; 2]; 8]; 8];
        for (y, edges) in edges[..count.1].iter_mut().enumerate() {
            for (x, edges) in edges[..count.0].iter_mut().enumerate() {
                *edges = self.edges((first.0 + x, first.1 + y), way);
            }
        }
        // along the edges, and across them
        let (along, over) = match way {
            Way::Across => (count.1, count.0),
            Way::Down => (count.0, count.1),
        };
        for from in (0..along).step_by(2) {
            for (at, half) in (0..over).flat_map(|at| [(at, 0), (at, 1)]) {
                let place = |next: usize| match way {
                    Way::Across => (at, from + next),
                    Way::Down => (from + next, at),
                };
                let edge = |next: usize| {
                    let (x, y) = place(next);
                    if from + next < along {
                        edges[y][x][half]
                    } else {
                        None
                    }
                };
                let mut line = |next: usize, pair: [Edge; 2], count: usize| {
                    let (x, y) = place(next);
                    let start = 8 * ((first.1 + y) * stride + first.0 + x);
                    let into = 4 * half * if way == Way::Across { 1 } else { stride };
                    let line = Line {
                        samples: &mut *samples,
                        stride,
                        at: start + into,
                        way,
                        count,
                    };
                    let limits = pair.map(|edge| self.limits[usize::from(edge.level)]);
                    S::smooth(line, pair[0].reach, limits, self.depth);
                };
                match [edge(0), edge(1)] {
                    [Some(one), Some(other)] if one.reach == other.reach => {
                        line(0, [one, other], 2);
                    }
                    pair => {
                        for (next, edge) in pair.into_iter().enumerate() {
                            if let Some(edge) = edge {
                                line(next, [edge; 2], 1);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The edge before a unit, and the one in it.
    #[inline]
    fn edges(&self, (column, row): (usize, usize), way: Way) -> [Option<Edge>; 2] {
        let rim = self.rims.at(column << self.shifts.0, row << self.shifts.1);
        let level = rim.level;
        if level == 0 {
            return [None; 2];
        }
        let (at, shift, count) = match way {
            Way::Across => (column, self.shifts.0, self.columns),
            Way::Down => (row, self.shifts.1, self.rows),
        };
        let within = usize::from(rim.within[way as usize]);
        // one in subsampled chroma is that of 16 by 16 samples at least
        let within = if shift > 0 { within | 3 } else { within };
        let transform = rim.transforms[usize::from(self.chroma)];
        // in units of 4 samples of the plane, and of luma
        let (edge, place) = (2 * at, (2 * at) << shift);
        let is_block = place & within == 0;
        let is_transform = !rim.still && edge.is_multiple_of(1 << transform);
        let before = (edge > 0 && (is_block || is_transform)).then(|| match transform {
            0 if !edge.is_multiple_of(8) => Reach::Two,
            0 | 1 => Reach::Four,
            _ if shift == 1 && place / 2 == count - 1 => Reach::Four,
            _ => Reach::Eight,
        });
        // at the right end of the picture chroma has none of those
        let is_last = way == Way::Down
            && self.shifts.0 == 1
            && self.columns % 2 == 1
            && 2 * column + 1 == self.columns;
        let is_inside = place + (1 << shift) < 2 * count;
        let inner = !rim.still && transform == 0 && is_inside && !is_last;
        [before, inner.then_some(Reach::Two)].map(|reach| reach.map(|reach| Edge { reach, level }))
    }
}

/// One edge, or two that are filtered at once, each 8 samples long.
pub(super) struct Line<'a, S> {
    samples: &'a mut [S],
    stride: usize,
    /// The first sample after the edge.
    at: usize,
    way: Way,
    count: usize,
}

/// Filters edges of samples of any depth.
pub(super) fn smooth<S: Sample>(line: Line<'_, S>, reach: Reach, limits: [[u16; 3]; 2], depth: u8) {
    let Line {
        samples,
        stride,
        at,
        way,
        count,
    } = line;
    let step = if way == Way::Across { stride } else { 1 };
    for (edge, limits) in limits.into_iter().enumerate().take(count) {
        let limits = Limits::new(|_| limits, depth);
        let at = at + 8 * edge * step;
        match (way, reach) {
            (Way::Across, Reach::Eight) => turned::<S, 16>(samples, stride, at, reach, &limits),
            (Way::Across, _) => turned::<S, 8>(samples, stride, at, reach, &limits),
            (Way::Down, Reach::Eight) => straight::<S, 16>(samples, stride, at, reach, &limits),
            (Way::Down, _) => straight::<S, 8>(samples, stride, at, reach, &limits),
        }
    }
}

/// Filters edges of bytes.
pub(super) fn smooth_bytes(line: Line<'_, u8>, reach: Reach, limits: [[u16; 3]; 2]) {
    let limits = Limits::of(limits[0], limits[1]);
    match (line.way, reach) {
        (Way::Across, Reach::Eight) => line.across_16(&limits),
        (Way::Across, _) => line.across_8(reach, &limits),
        (Way::Down, Reach::Eight) => line.down::<16>(reach, &limits),
        (Way::Down, _) => line.down::<8>(reach, &limits),
    }
}

impl Line<'_, u8> {
    #[inline(always)]
    fn down<const N: usize>(self, reach: Reach, limits: &Limits<Bytes>) {
        let first = self.at - N / 2 * self.stride;
        let mut near = array::from_fn(|row| {
            let samples = &self.samples[first + row * self.stride..];
            match samples.first_chunk() {
                Some(samples) if self.count == 2 => Bytes::load(samples),
                _ => {
                    // the same ones again
                    let part: [u8; 8] = samples.first_chunk().copied().unwrap_or_default();
                    Bytes::load(&array::from_fn(|at| part[at % 8]))
                }
            }
        });
        for row in filter::<_, N>(&mut near, reach, limits) {
            let samples = &mut self.samples[first + row * self.stride..];
            if self.count == 2 {
                if let Some(samples) = samples.first_chunk_mut() {
                    near[row].store(samples);
                }
            } else if let Some(samples) = samples.first_chunk_mut() {
                [*samples, _] = near[row].two();
            }
        }
    }

    fn across_8(self, reach: Reach, limits: &Limits<Bytes>) {
        let first = self.at - 4;
        let rows = 8 * self.count;
        let mut near = Bytes::columns_8(|row| {
            let samples = &self.samples[first + row % rows * self.stride..];
            samples.first_chunk().copied().unwrap_or_default()
        });
        if filter::<_, 8>(&mut near, reach, limits).is_empty() {
            return;
        }
        let near = Bytes::rows_8(near);
        for (at, row) in near.iter().flat_map(|two| two.two()).enumerate().take(rows) {
            self.samples[first + at * self.stride..][..8].copy_from_slice(&row);
        }
    }

    fn across_16(self, limits: &Limits<Bytes>) {
        let first = self.at - 8;
        let rows = 8 * self.count;
        let mut near = Bytes::turned(array::from_fn(|row| {
            let samples = &self.samples[first + row % rows * self.stride..];
            samples.first_chunk().map_or(Bytes::zero(), Bytes::load)
        }));
        if filter::<_, 16>(&mut near, Reach::Eight, limits).is_empty() {
            return;
        }
        for (at, row) in Bytes::turned(near).into_iter().enumerate().take(rows) {
            if let Some(samples) = self.samples[first + at * self.stride..].first_chunk_mut() {
                row.store(samples);
            }
        }
    }
}

#[inline(always)]
fn load<S: Sample>(samples: &[S], at: usize) -> Short {
    samples[at..].first_chunk().map_or(Lane::zero(), S::load)
}

#[inline(always)]
fn store<S: Sample>(samples: &mut [S], at: usize, lane: Short) {
    if let Some(samples) = samples[at..].first_chunk_mut() {
        S::store(lane, samples);
    }
}

#[inline(always)]
fn straight<S: Sample, const N: usize>(
    samples: &mut [S],
    stride: usize,
    at: usize,
    reach: Reach,
    limits: &Limits<Short>,
) {
    let first = at - N / 2 * stride;
    let mut near = array::from_fn(|row| load(samples, first + row * stride));
    for row in filter::<_, N>(&mut near, reach, limits) {
        store(samples, first + row * stride, near[row]);
    }
}

#[inline(always)]
fn turned<S: Sample, const N: usize>(
    samples: &mut [S],
    stride: usize,
    at: usize,
    reach: Reach,
    limits: &Limits<Short>,
) {
    let first = at - N / 2;
    let mut near = [Lane::zero(); N];
    for (part, near) in near.as_chunks_mut().0.iter_mut().enumerate() {
        let row = |row: usize| load(samples, first + 8 * part + row * stride);
        *near = Short::turned(array::from_fn(row));
    }
    if filter::<_, N>(&mut near, reach, limits).is_empty() {
        return;
    }
    for (part, near) in near.as_chunks().0.iter().enumerate() {
        for (row, lane) in Short::turned(*near).into_iter().enumerate() {
            store(samples, first + 8 * part + row * stride, lane);
        }
    }
}

/// Filters by `N` samples across an edge. Gives which of them may have changed.
#[inline(always)]
fn filter<L: Near, const N: usize>(
    near: &mut [L; N],
    reach: Reach,
    limits: &Limits<L>,
) -> Range<usize> {
    let middle = N / 2;
    let kept = is_kept(near, 4, limits);
    if kept.every() {
        return 0..0;
    }
    let mut out = *near;
    narrow(&mut out, limits);
    let mut changed = middle - 2..middle + 2;
    let mut blend = |smooth: &[L; N], steep: L, places: Range<usize>| {
        for at in places.clone() {
            out[at] = steep.pick(out[at], smooth[at]);
        }
        changed = places;
    };
    let steep = is_steep(near, 1..4, limits);
    if reach != Reach::Two && !steep.or(kept).every() {
        blend(&L::smooth::<N, 3, 3>(near), steep, middle - 3..middle + 3);
        if reach == Reach::Eight {
            let steep = steep.or(is_steep(near, 4..8, limits));
            if !steep.or(kept).every() {
                blend(&L::smooth::<N, 7, 4>(near), steep, middle - 7..middle + 7);
            }
        }
    }
    for at in changed.clone() {
        near[at] = kept.pick(near[at], out[at]);
    }
    changed
}
