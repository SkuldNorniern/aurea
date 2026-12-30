//! Paints a picture and smooths it, in parts that follow each other on threads.
//!
//! Macroblocks from other pictures wait for nobody. The others need the samples at the left and above
//! as they are before they are smoothed, up to the next column. Smoothing goes in the same order, two
//! columns later, when nobody needs the samples as they were. So each row is some columns behind the
//! one above, and a part hands its last rows of samples to the next one.

use alloc::vec;
use alloc::vec::Vec;
use core::array;
use core::ops::Range;

use super::cell::Place;
use super::deblock::{Edges, Ground};
use super::levels::Queue;
use super::paint::{Painter, Rows, Target};
use crate::Error;
use crate::common::crew::{Giver, Taker, each, pipe, threads};
use crate::common::sample::Sample;
use crate::frame::Planes;

/// Rows of macroblocks in a part, and columns that it does before it hands them on.
const ROWS: usize = 4;
const COLUMNS: usize = 12;
/// Columns that smoothing is behind painting.
const BEHIND: usize = 2;

/// A picture that was read.
pub(super) struct Wave<'a> {
    pub(super) edges: Edges<'a>,
    /// The coefficients of each slice.
    pub(super) queues: &'a [Queue],
}

/// What a part hands to the next one, with the columns of macroblocks it is of.
struct Last<S> {
    /// The last row of samples of each plane before it is smoothed.
    painted: (Range<usize>, [Vec<S>; 3]),
    /// The last rows when they are done.
    smooth: (Range<usize>, [Vec<S>; 3]),
}

/// Some rows of macroblocks.
struct Part<'a, S> {
    rows: Range<usize>,
    planes: [Ground<'a, S>; 3],
    before: Option<Taker<Last<S>>>,
    after: Option<Giver<Last<S>>>,
}

/// Paints a part.
struct Runner<'a, S> {
    wave: &'a Wave<'a>,
    part: Part<'a, S>,
    /// One for each slice.
    painters: Vec<Painter<'a, S>>,
    /// The row of samples above the part, before it is smoothed.
    above: [Vec<S>; 3],
    /// Three macroblocks beside each other, twice, to paint the one in the middle below with those
    /// above.
    small: [Vec<S>; 3],
}

impl Wave<'_> {
    pub(super) fn paint<S: Sample>(&self, out: &mut Planes<S>) -> Result<(), Error> {
        let shape = self.edges.shape;
        let threads = threads(256 * (shape.columns * shape.rows / shape.step) as u64);
        // rows of fields take turns, and have others above them
        let is_whole = threads == 1 || shape.step > 1 || shape.mixed;
        let height = if is_whole { shape.rows } else { ROWS };
        let aboves = each(self.parts(out, height), threads, |part| {
            Runner::new(self, part)?.run()
        })?;
        for (first, aboves) in aboves {
            let planes = out.all_mut().into_iter().zip(aboves).enumerate();
            for (plane, ((samples, stride), above)) in planes {
                let end = first * self.edges.size(plane).1 * stride;
                samples[end - above.len()..end].copy_from_slice(&above);
            }
        }
        Ok(())
    }

    fn parts<'a, S: Sample>(&self, out: &'a mut Planes<S>, height: usize) -> Vec<Part<'a, S>> {
        let rows = self.edges.shape.rows;
        let mut planes = out.all_mut();
        let mut before = None;
        let mut parts = Vec::with_capacity(rows.div_ceil(height));
        for first in (0..rows).step_by(height) {
            let end = (first + height).min(rows);
            let mut plane = 0;
            let grounds = planes.each_mut().map(|(rest, stride)| {
                let count = (end - first) * self.edges.size(plane).1 * *stride;
                plane += 1;
                let samples = rest.split_off_mut(..count).unwrap_or_default();
                Ground::new(samples, *stride, first)
            });
            let (after, next) = if end < rows {
                let (giver, taker) = pipe();
                (Some(giver), Some(taker))
            } else {
                (None, None)
            };
            parts.push(Part {
                rows: first..end,
                planes: grounds,
                before,
                after,
            });
            before = next;
        }
        parts
    }
}

impl<'a, S: Sample> Runner<'a, S> {
    fn new(wave: &'a Wave<'a>, part: Part<'a, S>) -> Result<Self, Error> {
        let slices = wave.edges.slices.iter().zip(wave.queues);
        let painters = slices.map(|parts| Painter::new(parts, part.rows.start));
        let is_first = part.rows.start == 0;
        let samples = |count: usize| vec![S::default(); if is_first { 0 } else { count }];
        let size = |plane: usize| wave.edges.size(plane);
        Ok(Self {
            wave,
            painters: painters.collect::<Result<_, _>>()?,
            above: array::from_fn(|plane| samples(part.planes[plane].stride)),
            small: array::from_fn(|plane| samples(6 * size(plane).0 * size(plane).1)),
            part,
        })
    }

    /// Paints and smooths all of it. Gives its first row and the samples above that, which belong
    /// there.
    fn run(mut self) -> Result<(usize, [Vec<S>; 3]), Error> {
        let shape = self.wave.edges.shape;
        let rows = self.part.rows.clone();
        let places = |rows| {
            let numbers = shape.numbers(rows);
            numbers.filter_map(move |number| shape.place(number))
        };
        let is_whole = rows == (0..shape.rows);
        for place in places(&rows) {
            if is_whole || !self.is_intra(place) {
                self.paint(place)?;
            }
        }
        if is_whole {
            for place in places(&rows) {
                self.wave.edges.smooth(place, &mut self.part.planes);
            }
        } else {
            let mut end = 0;
            while end < shape.columns {
                let from = end;
                end = self.wait(from)?;
                self.paint_up((from, end))?;
                // before any of them are smoothed
                let painted = self.last((from, end), 0, 1);
                self.smooth_up((from, end));
                // the next macroblock may change the last one
                let smooth = self.last((from, end), BEHIND + 1, Ground::<S>::REACH);
                if let Some(after) = &self.part.after {
                    after.give(Last { painted, smooth });
                }
            }
        }
        Ok((rows.start, self.part.planes.map(|plane| plane.above)))
    }

    fn is_intra(&self, place: Place) -> bool {
        self.wave.edges.cells[place.index].is_intra()
    }

    /// The columns that a row does when the first one does `from..end`, and it is `behind` by some.
    fn columns(&self, (from, end): (usize, usize), behind: usize) -> Range<usize> {
        let all = self.wave.edges.shape.columns;
        let of = |column: usize| {
            if column == all {
                all
            } else {
                column.saturating_sub(behind)
            }
        };
        of(from)..of(end)
    }

    const fn place(&self, row: usize, column: usize) -> Place {
        Place {
            column,
            row,
            index: row * self.wave.edges.shape.columns + column,
        }
    }

    /// Paints when the first row goes on that far.
    fn paint_up(&mut self, first: (usize, usize)) -> Result<(), Error> {
        for (behind, row) in self.part.rows.clone().enumerate() {
            for column in self.columns(first, behind) {
                let place = self.place(row, column);
                if !self.is_intra(place) {
                    continue;
                }
                if behind == 0 && row > 0 {
                    self.paint_first(place)?;
                } else {
                    self.paint(place)?;
                }
            }
        }
        Ok(())
    }

    fn smooth_up(&mut self, first: (usize, usize)) {
        for (behind, row) in self.part.rows.clone().enumerate() {
            for column in self.columns(first, behind + BEHIND) {
                let place = self.place(row, column);
                self.wave.edges.smooth(place, &mut self.part.planes);
            }
        }
    }

    fn paint(&mut self, place: Place) -> Result<(), Error> {
        let planes = self.part.planes.each_mut();
        let out = planes.map(|plane| (&mut *plane.samples, plane.stride));
        let to = (place.column, place.row);
        paint(&self.wave.edges, &mut self.painters, (place, to), out)
    }

    /// Paints a macroblock of the first row, which looks at samples above.
    fn paint_first(&mut self, place: Place) -> Result<(), Error> {
        let edges = &self.wave.edges;
        let column = place.column;
        for (plane, small) in self.small.iter_mut().enumerate() {
            let (width, height) = edges.size(plane);
            let Ground {
                samples, stride, ..
            } = &self.part.planes[plane];
            // the first column has none at its left
            let skipped = if column == 0 { width } else { 0 };
            let from = &self.above[plane][(column * width + skipped).saturating_sub(width)..];
            let rows = small.chunks_mut(3 * width).skip(height - 1);
            for (at, row) in rows.enumerate() {
                if at == 0 {
                    for (out, sample) in row[skipped..].iter_mut().zip(from) {
                        *out = *sample;
                    }
                } else if column > 0 {
                    row[width - 1] = samples[(at - 1) * stride + column * width - 1];
                }
            }
        }
        let mut widths = [0, 1, 2].map(|plane| edges.size(plane).0).into_iter();
        let out = self.small.each_mut().map(|small| {
            let width = widths.next().unwrap_or_default();
            (small.as_mut_slice(), 3 * width)
        });
        paint(edges, &mut self.painters, (place, (1, place.row + 1)), out)?;
        for (plane, small) in self.small.iter().enumerate() {
            let (width, height) = edges.size(plane);
            let ground = &mut self.part.planes[plane];
            let rows = ground.samples.chunks_mut(ground.stride);
            for (out, row) in rows.zip(small.chunks(3 * width).skip(height)) {
                out[column * width..][..width].copy_from_slice(&row[width..2 * width]);
            }
        }
        Ok(())
    }

    /// Waits for the samples above. Gives the column up to which the first row can go on.
    fn wait(&mut self, from: usize) -> Result<usize, Error> {
        let all = self.wave.edges.shape.columns;
        let Some(before) = &self.part.before else {
            return Ok((from + COLUMNS).min(all));
        };
        let Last { painted, smooth } = before.take().ok_or(Error::Damaged)?;
        for plane in 0..3 {
            let columns = self.samples(plane, &painted.0);
            self.above[plane][columns].copy_from_slice(&painted.1[plane]);
            let columns = self.samples(plane, &smooth.0);
            self.part.planes[plane].take(columns, &smooth.1[plane]);
        }
        let end = painted.0.end;
        // the next column is needed too
        Ok(if end == all {
            all
        } else {
            end.saturating_sub(1)
        })
    }

    /// The last rows of samples of each plane, in the columns that the last row does when the first one
    /// goes on that far.
    fn last(
        &self,
        first: (usize, usize),
        behind: usize,
        count: usize,
    ) -> (Range<usize>, [Vec<S>; 3]) {
        if self.part.after.is_none() {
            return (0..0, array::from_fn(|_| Vec::new()));
        }
        let columns = self.columns(first, self.part.rows.len() - 1 + behind);
        let last = array::from_fn(|plane| {
            self.part.planes[plane].last(count, self.samples(plane, &columns))
        });
        (columns, last)
    }

    /// The columns of samples in some of macroblocks.
    fn samples(&self, plane: usize, columns: &Range<usize>) -> Range<usize> {
        let width = self.wave.edges.size(plane).0;
        width * columns.start..width * columns.end
    }
}

/// Paints a macroblock to a column and a row of `out`.
fn paint<S: Sample>(
    edges: &Edges<'_>,
    painters: &mut [Painter<'_, S>],
    (place, (column, row)): (Place, (usize, usize)),
    mut out: Rows<'_, S>,
) -> Result<(), Error> {
    let target = Target {
        cell: &edges.cells[place.index],
        motion: &edges.motion[place.index],
        column,
        row,
    };
    let painter = usize::from(target.cell.slice).checked_sub(1);
    let painter = painter.and_then(|at| painters.get_mut(at));
    painter.ok_or(Error::Damaged)?.paint(&mut out, target)
}
