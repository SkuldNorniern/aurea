//! Where the blocks of the references were going at the time of a frame (7.9 and 7.19 of the
//! specification).

use super::super::cells::Cells;
use super::super::frame::Cell;
use super::super::header::{Clock, FrameHeader};
use super::super::reference::Reference;
use super::Scale;
use super::vector::Vector;
use crate::Error;
use crate::common::crew::each;
use crate::common::grid::Grid;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr;

/// Most frames a vector is scaled for.
const FARTHEST: i32 = 31;
/// Units of 8 samples in 64: no path is followed from one such band of rows to another.
const BAND: usize = 8;

/// The part of a vector for one of so many frames, in 14 bits after the point.
const SHARES: [u16; 32] = {
    let mut shares = [0; 32];
    let mut frames = 1;
    while frames < 32 {
        shares[frames] = (1 << 14) / frames as u16;
        frames += 1;
    }
    shares
};

/// How 8 by 8 samples moved in some frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Path {
    vector: Vector,
    /// How many, 0 when it is not known.
    frames: u8,
}

impl Path {
    /// How far they move in as many `frames`.
    pub(super) fn over(self, frames: i32) -> Option<Vector> {
        const MOST: i32 = (1 << 14) - 1;
        if self.frames == 0 {
            return None;
        }
        let share = i32::from(SHARES[usize::from(self.frames & 31)]);
        let by = frames.clamp(-FARTHEST, FARTHEST) * share;
        Some(self.vector.each(|way| {
            let scaled = way * by;
            let half = 1 << 13;
            (scaled.signum() * ((scaled.abs() + half) >> 14)).clamp(-MOST, MOST)
        }))
    }
}

/// What a frame leaves for the paths of others, for each 8 by 8 samples. Works on so many `threads`.
pub(in super::super) fn paths(
    cells: &Cells,
    header: &FrameHeader,
    clock: Clock,
    threads: usize,
) -> Result<Grid<Path>, Error> {
    let since = header
        .orders
        .map(|order| clock.distance(header.order, order));
    let columns = cells.columns() / 2;
    let mut paths = Grid::new((columns, cells.rows() / 2), Path::default())?;
    if header.is_intra() {
        return Ok(paths);
    }
    let bands = paths.values.chunks_mut(BAND * columns).enumerate();
    each(bands.collect(), threads, |(band, paths)| {
        for (at, paths) in paths.chunks_mut(columns).enumerate() {
            let row = 2 * (BAND * band + at) + 1;
            // those of one block are the same
            let mut last = (cells.at(1, row), path_of(cells.at(1, row), &since));
            for (column, path) in paths.iter_mut().enumerate() {
                let cell = cells.at(2 * column + 1, row);
                if !ptr::eq(cell, last.0) {
                    last = (cell, path_of(cell, &since));
                }
                *path = last.1;
            }
        }
        Ok(())
    })?;
    Ok(paths)
}

/// What a block leaves: the vector from the last of its references that came before.
fn path_of(cell: &Cell, since: &[i32; 8]) -> Path {
    /// Longest vector that is kept.
    const LONGEST: u16 = (1 << 12) - 1;
    let mut path = Path::default();
    for (&reference, vector) in cell.references.iter().zip(cell.vectors) {
        let Some(frames) = known(since, reference) else {
            continue;
        };
        let longest = vector.down.unsigned_abs().max(vector.across.unsigned_abs());
        if frames > 0 && longest <= LONGEST {
            path = Path {
                vector,
                // too far ones are not used, as these
                frames: if frames > FARTHEST { 0 } else { frames as u8 },
            };
        }
    }
    path
}

/// How many frames ago a reference was, `None` when there is none.
fn known(since: &[i32; 8], reference: i8) -> Option<i32> {
    let at = usize::try_from(reference).ok().filter(|&at| at > 0)?;
    since.get(at).copied()
}

/// The paths through a frame, from those of its references. Works on so many `threads`.
pub(in super::super) fn field(
    header: &FrameHeader,
    references: &[(Arc<Reference>, Option<Scale>)],
    clock: Clock,
    (columns, rows): (usize, usize),
    threads: usize,
) -> Result<Grid<Path>, Error> {
    const LAST: usize = 0;
    const LAST_2: usize = 1;
    const GOLDEN: usize = 3;
    /// The nearest later ones, then the last.
    const LATER: [usize; 3] = [4, 5, 6];
    /// Later ones that are used at most when the last is too, less one.
    const ENOUGH: usize = 2;
    let (columns, rows) = (columns / 2, rows / 2);
    let order = |at: usize| header.orders[at + 1];
    let is_like = |at: usize| {
        let (reference, _) = &references[at];
        let paths = &reference.paths;
        !reference.header.is_intra() && paths.columns == columns && paths.rows() == rows
    };
    let mut sources = Vec::with_capacity(4);
    let mut add = |at: usize, before: bool| {
        let away = clock.distance(order(at), header.order);
        if away.abs() <= FARTHEST {
            sources.push(Source {
                paths: &references[at].0.paths,
                away,
                // the way from the frame is the other one
                sign: if before { -1 } else { 1 },
            });
        }
    };
    let (last, _) = references.first().ok_or(Error::Damaged)?;
    if last.header.orders[LATER[2] + 1] != order(GOLDEN) && is_like(LAST) {
        add(LAST, true);
    }
    let mut used = 0;
    for at in LATER {
        if used < ENOUGH && clock.distance(order(at), header.order) > 0 && is_like(at) {
            used += 1;
            add(at, false);
        }
    }
    if used < ENOUGH && is_like(LAST_2) {
        add(LAST_2, true);
    }
    let mut field = Grid::new((columns, rows), Path::default())?;
    let bands = field.values.chunks_mut(BAND * columns).enumerate();
    each(bands.collect(), threads, |(band, field)| {
        for source in &sources {
            source.project(field, BAND * band);
        }
        Ok(())
    })?;
    Ok(field)
}

/// A reference whose paths go through the frame.
struct Source<'a> {
    paths: &'a Grid<Path>,
    /// Frames from the one that is decoded to it.
    away: i32,
    sign: i32,
}

impl Source<'_> {
    /// Follows the paths to where they pass the frame, for the rows of `field` from `first` on. None
    /// leaves them.
    fn project(&self, field: &mut [Path], first: usize) {
        let columns = self.paths.columns;
        let rows = field.len() / columns;
        // most are as the one before
        let (mut last, mut by) = (Path::default(), None);
        for row in 0..rows {
            let from = self.paths.values[(first + row) * columns..][..columns].iter();
            for (column, &path) in from.enumerate() {
                if path != last {
                    let vector = path.over(self.away * self.sign);
                    let step = |way: i16| self.sign * i32::from(way);
                    by = vector.map(|vector| (step(vector.down), step(vector.across)));
                    last = path;
                }
                let Some((down, across)) = by else {
                    continue;
                };
                let down = passed(row, down, rows, 0);
                let across = passed(column, across, columns, 8);
                if let (Some(row), Some(column)) = (down, across) {
                    field[row * columns + column] = path;
                }
            }
        }
    }
}

/// The unit of 8 samples that is `by` from one, when it is below `end` and no more than `far` from
/// the 64 samples that one is in.
fn passed(at: usize, by: i32, end: usize, far: i32) -> Option<usize> {
    let first = (at >> 3 << 3) as i32;
    let place = at as i32 + by.signum() * (by.abs() >> 6);
    let near = (first - far..first + 8 + far).contains(&place);
    usize::try_from(place)
        .ok()
        .filter(|&place| near && place < end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_as_long_as_its_frames() {
        let path = Path {
            vector: Vector::new(-40, 24),
            frames: 4,
        };
        assert_eq!(path.over(2), Some(Vector::new(-20, 12)));
        assert_eq!(path.over(-1), Some(Vector::new(10, -6)));
        assert_eq!(Path::default().over(1), None);
    }

    #[test]
    fn paths_stay_near_their_samples() {
        assert_eq!(passed(3, 2 * 64, 30, 0), Some(5));
        assert_eq!(passed(3, 5 * 64, 30, 0), None);
        assert_eq!(passed(3, 5 * 64, 30, 8), Some(8));
        assert_eq!(passed(3, -4 * 64, 30, 8), None);
    }
}
