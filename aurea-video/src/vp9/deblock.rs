//! Smooths the edges of blocks and transforms (8.8 of the specification).

use alloc::vec::Vec;
use core::array;
use core::ops::Range;

use super::block::{Cell, NEAR, NEAREST, NEW, Size};
use super::header::{Feature, Header};
use super::mode::Settings;
use super::sample::Sample;
use crate::Error;
use crate::common::crew::each;
use crate::common::edge::{Limits, is_kept, is_steep, limits, narrow, smooth};
use crate::common::grid::Grid;
use crate::common::lane::{Lane, Samples, Short};
use crate::frame::Planes;

const MAX_LEVEL: i32 = 63;

/// The direction edges are crossed in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Across,
    Down,
}

/// The samples on each side that an edge is filtered by, at most.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Two,
    Four,
    Eight,
}

/// Filters every plane.
pub(super) fn deblock<S: Sample>(
    settings: &Settings<'_>,
    cells: &Grid<Cell>,
    planes: &mut Planes<S>,
    threads: usize,
) -> Result<(), Error> {
    let header = settings.header;
    if header.filter.level == 0 {
        return Ok(());
    }
    let edges = |plane: usize| Edges {
        cells,
        shifts: if plane > 0 {
            header.format.shifts
        } else {
            (0, 0)
        },
        chroma: plane > 0,
        columns: settings.columns,
        rows: settings.rows,
        levels: array::from_fn(|segment| levels(header, segment as u8)),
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

/// How strongly the edges of a segment's blocks are filtered, by the first reference and whether the
/// block moved.
fn levels(header: &Header, segment: u8) -> [[u8; 2]; 4] {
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
    cells: &'a Grid<Cell>,
    shifts: (u8, u8),
    chroma: bool,
    /// Cells of the picture.
    columns: usize,
    rows: usize,
    levels: [[[u8; 2]; 4]; 8],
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
        for row in rows {
            for column in columns.clone() {
                let cell = self.cells.at(column << self.shifts.0, row << self.shifts.1);
                let moved = matches!(cell.mode, NEAREST | NEAR | NEW);
                let levels = &self.levels[usize::from(cell.segment)];
                let level = levels[cell.references[0] as usize][usize::from(moved)];
                if level == 0 {
                    continue;
                }
                let limits = Limits::new(|_| self.limits[usize::from(level)], self.depth);
                let transform = if self.chroma {
                    cell.chroma_transform(self.shifts)
                } else {
                    cell.transform
                };
                // the edge before the unit, then the one in it
                for half in 0..2 {
                    let Some(reach) = self.reach((cell, transform), (column, row), half, way)
                    else {
                        continue;
                    };
                    let at = 8 * (row * stride + column);
                    match way {
                        Way::Across => across(samples, stride, at + 4 * half, reach, &limits),
                        Way::Down => down(samples, stride, at + 4 * half * stride, reach, &limits),
                    }
                }
            }
        }
    }

    /// How an edge of a unit is filtered, if it is.
    fn reach(
        &self,
        (cell, transform): (&Cell, u8),
        (column, row): (usize, usize),
        half: usize,
        way: Way,
    ) -> Option<Reach> {
        let (at, shift, count) = match way {
            Way::Across => (column, self.shifts.0, self.columns),
            Way::Down => (row, self.shifts.1, self.rows),
        };
        // in units of 4 samples of the plane, and of luma
        let edge = 2 * at + half;
        let place = edge << shift;
        if edge == 0 || place >= 2 * count {
            return None;
        }
        let size = if shift > 0 {
            cell.size.max(Size::part(1, 0))
        } else {
            cell.size
        };
        let (across, down) = size.cells();
        let len = if way == Way::Across { across } else { down };
        if !place.is_multiple_of(2 * len) {
            let is_last = way == Way::Down
                && self.shifts.0 == 1
                && self.columns % 2 == 1
                && half == 1
                && 2 * column + 1 >= self.columns;
            let is_same = cell.skip && cell.is_inter();
            if is_last || is_same || !edge.is_multiple_of(1 << transform) {
                return None;
            }
        }
        Some(match transform {
            0 if !edge.is_multiple_of(8) => Reach::Two,
            0 | 1 => Reach::Four,
            _ if shift == 1 && place / 2 == count - 1 => Reach::Four,
            _ => Reach::Eight,
        })
    }
}

/// Filters a vertical edge of 8 rows, before the sample `at`.
fn across<S: Sample>(samples: &mut [S], stride: usize, at: usize, reach: Reach, limits: &Limits) {
    match reach {
        Reach::Eight => turned::<S, 16>(samples, stride, at, reach, limits),
        _ => turned::<S, 8>(samples, stride, at, reach, limits),
    }
}

/// Filters a horizontal edge of 8 samples, above the sample `at`.
fn down<S: Sample>(samples: &mut [S], stride: usize, at: usize, reach: Reach, limits: &Limits) {
    match reach {
        Reach::Eight => straight::<S, 16>(samples, stride, at, reach, limits),
        _ => straight::<S, 8>(samples, stride, at, reach, limits),
    }
}

#[inline(always)]
fn load<S: Sample>(samples: &[S], at: usize) -> Short {
    samples[at..].first_chunk().map_or(Short::zero(), S::load)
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
    limits: &Limits,
) {
    let first = at - N / 2 * stride;
    let mut near = array::from_fn(|row| load(samples, first + row * stride));
    for row in filter::<N>(&mut near, reach, limits) {
        store(samples, first + row * stride, near[row]);
    }
}

#[inline(always)]
fn turned<S: Sample, const N: usize>(
    samples: &mut [S],
    stride: usize,
    at: usize,
    reach: Reach,
    limits: &Limits,
) {
    let first = at - N / 2;
    let mut near = [Short::zero(); N];
    for (part, near) in near.as_chunks_mut().0.iter_mut().enumerate() {
        let row = |row: usize| load(samples, first + 8 * part + row * stride);
        *near = Short::turned(array::from_fn(row));
    }
    if filter::<N>(&mut near, reach, limits).is_empty() {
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
fn filter<const N: usize>(near: &mut [Short; N], reach: Reach, limits: &Limits) -> Range<usize> {
    let middle = N / 2;
    let kept = is_kept(near, 4, limits);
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
    let steep = is_steep(near, 1..4, limits);
    if reach != Reach::Two && !steep.or(kept).every() {
        blend(&smooth::<N, 3, 3>(near), steep, middle - 3..middle + 3);
        if reach == Reach::Eight {
            let steep = steep.or(is_steep(near, 4..8, limits));
            if !steep.or(kept).every() {
                blend(&smooth::<N, 7, 4>(near), steep, middle - 7..middle + 7);
            }
        }
    }
    for at in changed.clone() {
        near[at] = kept.pick(near[at], out[at]);
    }
    changed
}
