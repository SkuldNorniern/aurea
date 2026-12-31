//! Paints a picture and smooths it, in rows of tree units that follow each other on threads.
//!
//! Blocks from other pictures wait for nobody. The others need the samples at the left and above as
//! they are before they are smoothed, up to the next tree unit. So each row hands its last samples on
//! before it smooths the edges between columns. Those between rows follow when all of that is done, and
//! the offsets at the end.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::array;
use core::ops::Range;

use super::map::Map;
use super::paint::{Canvas, Painter, Rows};
use super::queue::Queue;
use super::sets::Sequence;
use super::smooth::{Edges, offsets};
use super::unit::Slice;
use crate::Error;
use crate::common::crew::{Giver, Taker, each, pipe, threads};
use crate::common::sample::Sample;
use crate::frame::Planes;

/// Columns of samples that a row paints before it hands them on.
const COLUMNS: usize = 128;

/// All that was read of a picture.
#[derive(Clone, Copy)]
pub(super) struct Read<'a> {
    pub(super) sequence: &'a Sequence,
    pub(super) slices: &'a [Slice],
    pub(super) map: &'a Map,
    pub(super) queue: &'a Queue,
}

impl Read<'_> {
    /// The columns and rows of a plane.
    pub(super) fn size(&self, plane: usize) -> (usize, usize) {
        let (across, down) = self.sequence.shifts(plane);
        (self.sequence.width >> across, self.sequence.height >> down)
    }

    /// The samples of a tree unit across and down.
    pub(super) fn unit(&self, plane: usize) -> (usize, usize) {
        let (across, down) = self.sequence.shifts(plane);
        let side = 1 << self.sequence.units.1;
        (side >> across, side >> down)
    }

    /// The columns and rows of tree units.
    pub(super) fn units(&self) -> (usize, usize) {
        let columns = self.sequence.width.div_ceil(1 << self.sequence.units.1);
        (columns, self.map.units.len() / columns)
    }
}

pub(super) struct Wave<'a, S> {
    pub(super) read: Read<'a>,
    /// The samples of the references, by their places in the moments of slices.
    pub(super) references: &'a [Option<Arc<Planes<S>>>],
}

/// The last samples of some columns of a row, in each plane.
struct Last<S>(Range<usize>, [Vec<S>; 3]);

/// A row of tree units.
struct Row<'a, S> {
    number: usize,
    planes: [Rows<'a, S>; 3],
    before: Option<Taker<Last<S>>>,
    after: Option<Giver<Last<S>>>,
}

impl<S: Sample> Wave<'_, S> {
    pub(super) fn paint(&self, out: &mut Planes<S>) -> Result<(), Error> {
        let size = self.read.size(0);
        let threads = threads((size.0 * size.1) as u64);
        each(self.rows(out), threads, |row| self.row(row))?;
        let edges = Edges { read: self.read };
        if edges.are_there() {
            each(self.strips(out, 4), threads, |mut strip| {
                for (plane, rows) in strip.iter_mut().enumerate().take(self.planes()) {
                    edges.down(plane, rows);
                }
                Ok(())
            })?;
        }
        if self
            .read
            .slices
            .iter()
            .any(|slice| slice.header.offsets != [false; 2])
        {
            let borders = offsets::Borders::new(&self.read, out);
            let strips = self.strips(out, 0).into_iter().enumerate().collect();
            each(
                strips,
                threads,
                |(row, mut strip): (usize, [Rows<'_, S>; 3])| {
                    for (plane, rows) in strip.iter_mut().enumerate().take(self.planes()) {
                        offsets::change(&self.read, (plane, row), rows, &borders);
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    fn planes(&self) -> usize {
        self.read.sequence.planes()
    }

    /// The samples of each row of tree units, and those of each plane `up` rows higher.
    fn strips<'a>(&self, out: &'a mut Planes<S>, up: usize) -> Vec<[Rows<'a, S>; 3]> {
        let rows = self.read.units().1;
        let mut planes = out.all_mut();
        let mut firsts = [0; 3];
        let strips = (1..=rows).map(|row| {
            array::from_fn(|plane| {
                let (rest, stride) = &mut planes[plane];
                let height = self.read.size(plane).1;
                let end = if row == rows {
                    height
                } else {
                    row * self.read.unit(plane).1 - (up >> self.read.sequence.shifts(plane).1)
                };
                let first = firsts[plane];
                firsts[plane] = end;
                let samples = rest.split_off_mut(..(end - first) * *stride);
                Rows {
                    samples: samples.unwrap_or_default(),
                    stride: *stride,
                    first,
                }
            })
        });
        strips.collect()
    }

    fn rows<'a>(&self, out: &'a mut Planes<S>) -> Vec<Row<'a, S>> {
        let strips = self.strips(out, 0);
        let count = strips.len();
        let mut before = None;
        let rows = strips.into_iter().enumerate().map(|(number, planes)| {
            let (after, next) = if number + 1 < count {
                let (giver, taker) = pipe();
                (Some(giver), Some(taker))
            } else {
                (None, None)
            };
            let row = Row {
                number,
                planes,
                before: before.take(),
                after,
            };
            before = next;
            row
        });
        rows.collect()
    }

    /// Paints a row and smooths the edges between its columns.
    fn row(&self, row: Row<'_, S>) -> Result<(), Error> {
        let Row {
            number,
            planes,
            before,
            after,
        } = row;
        let columns = self.read.units().0;
        let above = |plane: usize| {
            let count = if number == 0 {
                0
            } else {
                self.read.size(plane).0
            };
            vec![S::default(); count]
        };
        let mut canvas = Canvas {
            planes,
            above: array::from_fn(above),
        };
        let mut painter = Painter::new(self.read, self.references);
        let units = &self.read.map.units[number * columns..][..columns];
        for unit in units {
            painter.inter(&mut canvas, unit)?;
        }
        let step = COLUMNS >> self.read.sequence.units.1;
        let mut there = if before.is_some() { 0 } else { columns };
        for first in (0..columns).step_by(step) {
            let end = (first + step).min(columns);
            // those above to the right are needed too
            while there < (end + 1).min(columns) {
                let taken = before.as_ref().and_then(Taker::take);
                let Last(range, last) = taken.ok_or(Error::Damaged)?;
                there = range.end;
                for (plane, last) in last.iter().enumerate() {
                    let start = range.start * self.read.unit(plane).0;
                    canvas.above[plane][start..][..last.len()].copy_from_slice(last);
                }
            }
            for unit in &units[first..end] {
                painter.intra(&mut canvas, unit)?;
            }
            if let Some(after) = &after {
                after.give(Last(
                    first..end,
                    array::from_fn(|plane| {
                        let width = self.read.unit(plane).0;
                        let rows = &canvas.planes[plane];
                        let last = &rows.samples[rows.samples.len() - rows.stride..];
                        last[first * width..(end * width).min(rows.stride)].to_vec()
                    }),
                ));
            }
        }
        let edges = Edges { read: self.read };
        if edges.are_there() {
            for (plane, rows) in canvas.planes.iter_mut().enumerate().take(self.planes()) {
                edges.across(plane, rows);
            }
        }
        Ok(())
    }
}
