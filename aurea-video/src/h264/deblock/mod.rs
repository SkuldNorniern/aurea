//! Smooths the edges between blocks (8.7 of the specification).

mod filter;
mod ground;
mod line;
mod strength;

use self::filter::{Limits, Line, filter};
pub(super) use self::ground::Ground;
use self::strength::{Outer, Side, Strengths};
use super::cell::{Cell, Place, Shape};
use super::near::{Left, Within};
use super::picture::Motion;
use super::sets::Sequence;
use super::slice::Smoothing;
use super::transform::Spot;
use super::unit::Slice;
use crate::common::layout::Chroma;
use crate::common::sample::Sample;

/// A decoded picture before its edges are smoothed.
pub(super) struct Edges<'a> {
    pub(super) shape: Shape,
    pub(super) sequence: &'a Sequence,
    pub(super) slices: &'a [Slice],
    pub(super) cells: &'a [Cell],
    pub(super) motion: &'a [Motion],
}

/// The edges of one macroblock.
struct Work<'a> {
    place: Place,
    cell: &'a Cell,
    /// Beside the edges at the left and above.
    left: Option<Left>,
    top: Option<usize>,
    /// Those between columns, then between rows.
    inside: [Strengths; 2],
    /// Of the edge at the left when only one side is of a field: two for each 4 rows of a frame, or
    /// one for each 2 rows of a field.
    mixed: Option<[u8; 8]>,
    /// Of the edges with both fields above a macroblock that is of none.
    fields: Option<[[u8; 4]; 2]>,
    offsets: [i32; 2],
}

impl Edges<'_> {
    /// Smooths the edges of a macroblock, after those at the left and above.
    pub(super) fn smooth<S: Sample>(&self, place: Place, planes: &mut [Ground<'_, S>; 3]) {
        let Some(work) = self.work(place) else {
            return;
        };
        let count = if self.sequence.chroma == Chroma::None {
            1
        } else {
            3
        };
        for (plane, ground) in planes.iter_mut().enumerate().take(count) {
            self.plane(ground, plane, &work);
        }
    }

    /// How strong the edges of a macroblock are.
    fn work(&self, place: Place) -> Option<Work<'_>> {
        let cell = &self.cells[place.index];
        let header = &self.slices[usize::from(cell.slice).checked_sub(1)?].header;
        if header.smoothing == Smoothing::None {
            return None;
        }
        let within = Within {
            shape: self.shape,
            cells: self.cells,
            slice: (header.smoothing == Smoothing::Inside).then_some(cell.slice),
        };
        let near = within.near(place, cell.is_field);
        let own = self.side(place.index);
        let mut work = Work {
            place,
            cell,
            left: near.left,
            top: near.top,
            inside: own.inside(self.sequence.chroma != Chroma::Half),
            mixed: None,
            fields: None,
            offsets: header.offsets,
        };
        if let Some(left) = near.left {
            if left.is_mixed() {
                work.mixed = Some([0, 1, 2, 3, 4, 5, 6, 7].map(|at| {
                    let y = if cell.is_field {
                        2 * at
                    } else {
                        4 * (at / 2) + at % 2
                    };
                    let (there, row) = left.at(y);
                    let before = 4 * (row / 4) + 3;
                    self.side(there).beside(before, (own, 4 * (y / 4)))
                }));
            } else {
                work.inside[0][0] = self.side(left.cell()).edge(own, Outer::Left);
            }
        }
        if let Some(top) = near.top {
            let edge = |top: usize| self.side(top).edge(own, Outer::Top);
            let is_first = self.shape.mixed && place.row.is_multiple_of(2);
            if is_first && !cell.is_field && self.cells[top].is_field {
                work.fields = Some([edge(top - self.shape.columns), edge(top)]);
            } else {
                work.inside[1][0] = edge(top);
            }
        }
        Some(work)
    }

    fn side(&self, index: usize) -> Side<'_> {
        Side::new(&self.cells[index], &self.motion[index])
    }

    /// The samples of a macroblock across and down.
    pub(super) fn size(&self, plane: usize) -> (usize, usize) {
        let shifts = self.shifts(plane);
        (16 >> shifts.0, 16 >> shifts.1)
    }

    const fn shifts(&self, plane: usize) -> (u8, u8) {
        if plane == 0 {
            (0, 0)
        } else {
            self.sequence.chroma.shifts()
        }
    }

    fn plane<S: Sample>(&self, ground: &mut Ground<'_, S>, plane: usize, work: &Work<'_>) {
        let (chroma, shifts) = (self.sequence.chroma, self.shifts(plane));
        let size = self.size(plane);
        let stride = ground.stride;
        let place = (work.place.column, work.place.row - ground.first);
        let spot = Spot::of(place, work.cell.is_field, size, stride);
        let own = work.cell.quantizers[plane];
        let limits = |other: i8| self.limits(own, other, plane, work.offsets);
        let quantizer = |cell: usize| self.cells[cell].quantizers[plane];
        let is_alike = plane == 0 || chroma == Chroma::Whole;
        // edges of 8 by 8 that are not transformed by themselves
        let is_done = |edge: usize| is_alike && work.cell.is_large && edge % 2 == 1;
        let inside = limits(own);

        let line = |x: usize| Line {
            at: spot.at + x,
            across: 1,
            along: spot.stride,
        };
        if let Some(left) = work.left {
            if let Some(strengths) = work.mixed {
                let limits = |cell: usize| limits(quantizer(cell));
                self.mixed_edge(ground.samples, line(0), size.1, (left, strengths), limits);
            } else {
                let limits = limits(quantizer(left.cell()));
                filter(
                    ground.samples,
                    line(0),
                    size.1 / 4,
                    work.inside[0][0],
                    limits,
                );
            }
        }
        for edge in (1..size.0 / 4).filter(|&edge| !is_done(edge)) {
            let strengths = work.inside[0][edge << shifts.0];
            filter(
                ground.samples,
                line(4 * edge),
                size.1 / 4,
                strengths,
                inside,
            );
        }

        let line = |y: usize| Line {
            at: spot.at + y * spot.stride,
            across: spot.stride,
            along: 1,
        };
        if let Some(top) = work.top {
            if let Some(fields) = work.fields {
                let first = top - self.shape.columns;
                for (row, (strengths, top)) in fields.into_iter().zip([first, top]).enumerate() {
                    let line = Line {
                        at: spot.at + row * stride,
                        across: 2 * stride,
                        along: 1,
                    };
                    filter(
                        ground.samples,
                        line,
                        size.0 / 4,
                        strengths,
                        limits(quantizer(top)),
                    );
                }
            } else if ground.is_apart(work.place.row) {
                let limits = limits(quantizer(top));
                ground.filter_first(spot.at, size.0, work.inside[1][0], limits);
            } else {
                let limits = limits(quantizer(top));
                filter(
                    ground.samples,
                    line(0),
                    size.0 / 4,
                    work.inside[1][0],
                    limits,
                );
            }
        }
        for edge in (1..size.1 / 4).filter(|&edge| !is_done(edge)) {
            let strengths = work.inside[1][edge << shifts.1];
            filter(
                ground.samples,
                line(4 * edge),
                size.0 / 4,
                strengths,
                inside,
            );
        }
    }

    /// The edge at the left when only one side is of a field.
    fn mixed_edge<S: Sample>(
        &self,
        samples: &mut [S],
        line: Line,
        rows: usize,
        (left, strengths): (Left, [u8; 8]),
        limits: impl Fn(usize) -> Limits,
    ) {
        let cells = left.pair();
        let is_field = !self.cells[cells[0]].is_field;
        for y in 0..rows {
            // rows of a frame take turns, those of a field are of one macroblock after the other
            let (at, cell) = if is_field {
                (y * 8 / rows, 2 * y / rows)
            } else {
                (8 * y / rows / 2 * 2 + y % 2, y % 2)
            };
            let line = Line {
                at: line.at + y * line.along,
                ..line
            };
            line::smooth(samples, line, strengths[at], limits(cells[cell]));
        }
    }

    /// The limits of an edge between macroblocks with these quantizers (8.7.2.2).
    fn limits(&self, own: i8, other: i8, plane: usize, offsets: [i32; 2]) -> Limits {
        let mean = (i32::from(own) + i32::from(other) + 1) >> 1;
        let [a, b] = offsets.map(|offset| (mean + offset).clamp(0, 51) as usize);
        let depth = if plane == 0 {
            self.sequence.depth
        } else {
            self.sequence.chroma_depth
        };
        let more = depth - 8;
        let [one, two, three] = MOVES[a];
        Limits {
            alpha: i32::from(ALPHA[a]) << more,
            beta: i32::from(BETA[b]) << more,
            most: [0, one, two, three].map(|most| i32::from(most) << more),
            is_soft: plane > 0 && self.sequence.chroma.is_apart(),
            depth,
        }
    }
}

/// By the quantizer (tables 8-16 and 8-17).
#[rustfmt::skip]
const ALPHA: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 5, 6, 7, 8, 9, 10, 12, 13,
    15, 17, 20, 22, 25, 28, 32, 36, 40, 45, 50, 56, 63, 71, 80, 90, 101, 113, 127, 144, 162, 182,
    203, 226, 255, 255,
];
#[rustfmt::skip]
const BETA: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4,
    6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18,
];
#[rustfmt::skip]
const MOVES: [[u8; 3]; 52] = [
    [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0],
    [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0],
    [0, 0, 0], [0, 0, 1], [0, 0, 1], [0, 0, 1], [0, 0, 1], [0, 1, 1], [0, 1, 1], [1, 1, 1],
    [1, 1, 1], [1, 1, 1], [1, 1, 1], [1, 1, 2], [1, 1, 2], [1, 1, 2], [1, 1, 2], [1, 2, 3],
    [1, 2, 3], [2, 2, 3], [2, 2, 4], [2, 3, 4], [2, 3, 4], [3, 3, 5], [3, 4, 6], [3, 4, 6],
    [4, 5, 7], [4, 5, 8], [4, 6, 9], [5, 7, 10], [6, 8, 11], [6, 8, 13], [7, 10, 14], [8, 11, 16],
    [9, 12, 18], [10, 13, 20], [11, 15, 23], [13, 17, 25],
];
