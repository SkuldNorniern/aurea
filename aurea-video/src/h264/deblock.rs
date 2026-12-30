//! Smooths the edges between blocks (8.7 of the specification).

use super::cell::{Cell, Place, Shape};
use super::near::{Left, Within};
use super::picture::{Motion, Vector};
use super::sets::{Chroma, Sequence};
use super::slice::Smoothing;
use super::transform::Spot;
use super::unit::Slice;
use crate::common::sample::Sample;
use crate::frame::Planes;

/// A decoded picture before its edges are smoothed.
pub(super) struct Edges<'a> {
    pub(super) shape: Shape,
    pub(super) sequence: &'a Sequence,
    pub(super) slices: &'a [Slice],
    pub(super) cells: &'a [Cell],
    pub(super) motion: &'a [Motion],
}

/// How strongly each 4 samples of the edges in a macroblock are smoothed, 0 for not at all.
type Strengths = [[u8; 4]; 4];

/// The strongest, between macroblocks that are not predicted from others.
const MOST: u8 = 4;
const INTRA: u8 = 3;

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

/// A line of samples across an edge.
#[derive(Clone, Copy)]
struct Line {
    /// The first sample behind the edge.
    at: usize,
    /// From one sample to the next, away from the edge.
    across: usize,
    /// From one line to the next.
    along: usize,
}

/// From which differences on an edge is one of the picture.
#[derive(Clone, Copy)]
struct Limits {
    alpha: i32,
    beta: i32,
    /// How far samples may move, by strength.
    most: [i32; 4],
    is_soft: bool,
    depth: u8,
}

impl Edges<'_> {
    pub(super) fn smooth<S: Sample>(&self, out: &mut Planes<S>) {
        let shape = self.shape;
        for place in (0..).map_while(|number| shape.place(number)) {
            let Some(work) = self.work(place) else {
                continue;
            };
            let planes = if self.sequence.chroma == Chroma::None {
                1
            } else {
                3
            };
            for (plane, (samples, stride)) in out.all_mut().into_iter().enumerate().take(planes) {
                self.plane(samples, stride, plane, &work);
            }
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
        let mut work = Work {
            place,
            cell,
            left: near.left,
            top: near.top,
            inside: self.inside(place.index),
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
                    let before = (there, 4 * (row / 4) + 3);
                    self.strength(before, (place.index, 4 * (y / 4)), Some(true))
                }));
            } else {
                work.inside[0][0] = [0, 1, 2, 3].map(|row| {
                    let before = (left.cell(), 4 * row + 3);
                    self.strength(before, (place.index, 4 * row), Some(true))
                });
            }
        }
        if let Some(top) = near.top {
            let edge = |top: usize| {
                [0, 1, 2, 3].map(|column| {
                    self.strength((top, 12 + column), (place.index, column), Some(false))
                })
            };
            let is_first = self.shape.mixed && place.row.is_multiple_of(2);
            if is_first && !cell.is_field && self.cells[top].is_field {
                work.fields = Some([edge(top - self.shape.columns), edge(top)]);
            } else {
                work.inside[1][0] = edge(top);
            }
        }
        Some(work)
    }

    /// The strengths of all edges in a macroblock but the first ones.
    fn inside(&self, index: usize) -> [Strengths; 2] {
        let cell = &self.cells[index];
        if cell.is_intra() {
            return [[[INTRA; 4]; 4]; 2];
        }
        let mut strengths = [[[0; 4]; 4]; 2];
        let motion = &self.motion[index];
        let is_even = (0..2).all(|list| {
            motion.vectors[list] == [motion.vectors[list][0]; 16]
                && motion.refs[list] == [motion.refs[list][0]; 4]
        });
        if is_even && cell.coded & 15 == 0 {
            return strengths;
        }
        for edge in 1..4 {
            for at in 0..4 {
                let (across, down) = (4 * at + edge, 4 * edge + at);
                strengths[0][edge][at] = self.strength((index, across - 1), (index, across), None);
                strengths[1][edge][at] = self.strength((index, down - 4), (index, down), None);
            }
        }
        strengths
    }

    /// How strong the edge between two blocks is (8.7.2.1). `outer` when they are of two macroblocks,
    /// and whether these are side by side.
    fn strength(
        &self,
        (before, from): (usize, usize),
        (after, at): (usize, usize),
        outer: Option<bool>,
    ) -> u8 {
        let cells = [&self.cells[before], &self.cells[after]];
        if cells[0].is_intra() || cells[1].is_intra() {
            let is_frame = !cells[0].is_field && !cells[1].is_field;
            let is_most = outer.is_some_and(|is_beside| is_beside || is_frame);
            return if is_most { MOST } else { INTRA };
        }
        if has_levels(cells[0], from) || has_levels(cells[1], at) {
            return 2;
        }
        if cells[0].is_field != cells[1].is_field {
            return 1;
        }
        let blocks = [(&self.motion[before], from), (&self.motion[after], at)];
        u8::from(moves_apart(blocks, cells[0].is_field))
    }

    fn plane<S: Sample>(&self, samples: &mut [S], stride: usize, plane: usize, work: &Work<'_>) {
        let chroma = self.sequence.chroma;
        let shifts = if plane == 0 { (0, 0) } else { chroma.shifts() };
        let size = (16 >> shifts.0, 16 >> shifts.1);
        let place = (work.place.column, work.place.row);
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
                self.mixed_edge(samples, line(0), size.1, (left, strengths), limits);
            } else {
                let limits = limits(quantizer(left.cell()));
                filter(samples, line(0), size.1 / 4, work.inside[0][0], limits);
            }
        }
        for edge in (1..size.0 / 4).filter(|&edge| !is_done(edge)) {
            let strengths = work.inside[0][edge << shifts.0];
            filter(samples, line(4 * edge), size.1 / 4, strengths, inside);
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
                    filter(samples, line, size.0 / 4, strengths, limits(quantizer(top)));
                }
            } else {
                let limits = limits(quantizer(top));
                filter(samples, line(0), size.0 / 4, work.inside[1][0], limits);
            }
        }
        for edge in (1..size.1 / 4).filter(|&edge| !is_done(edge)) {
            let strengths = work.inside[1][edge << shifts.1];
            filter(samples, line(4 * edge), size.0 / 4, strengths, inside);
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
            filter_line(samples, line, strengths[at], limits(cells[cell]));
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

/// Whether a 4 by 4, or the 8 by 8 it is in, has coefficients.
fn has_levels(cell: &Cell, at: usize) -> bool {
    let counts = &cell.counts[0];
    if cell.is_large {
        let first = at / 8 * 8 + at % 4 / 2 * 2;
        [0, 1, 4, 5].iter().any(|at| counts[first + at] > 0)
    } else {
        counts[at] > 0
    }
}

/// Whether two blocks come from other pictures, or from places that are a sample or more apart.
fn moves_apart([(a, from), (b, at)]: [(&Motion, usize); 2], is_field: bool) -> bool {
    let part = |at: usize| at / 8 * 2 + at % 4 / 2;
    let ids = |motion: &Motion, at: usize| [0, 1].map(|list| motion.ids[list][part(at)]);
    let (first, second) = (ids(a, from), ids(b, at));
    let down = if is_field { 2 } else { 4 };
    let is_far = |(a, b): (Vector, Vector)| a.x.abs_diff(b.x) >= 4 || a.y.abs_diff(b.y) >= down;
    // with the lists of the second one as they are, or the other way around
    let differ = |turn: usize| {
        (0..2).any(|list| {
            first[list] != 0 && is_far((a.vectors[list][from], b.vectors[list ^ turn][at]))
        })
    };
    let is_same = first == second;
    let is_turned = first == [second[1], second[0]];
    match (is_same, is_turned) {
        (true, true) => differ(0) && differ(1),
        (true, false) => differ(0),
        (false, true) => differ(1),
        (false, false) => true,
    }
}

/// Smooths an edge of four parts with so many lines each.
#[inline]
fn filter<S: Sample>(
    samples: &mut [S],
    line: Line,
    lines: usize,
    strengths: [u8; 4],
    limits: Limits,
) {
    if limits.alpha == 0 || limits.beta == 0 {
        return;
    }
    for (part, strength) in strengths.into_iter().enumerate() {
        if strength == 0 {
            continue;
        }
        for at in part * lines..(part + 1) * lines {
            let line = Line {
                at: line.at + at * line.along,
                ..line
            };
            filter_line(samples, line, strength, limits);
        }
    }
}

/// Smooths one line of samples across an edge (8.7.2.3 and 8.7.2.4).
#[inline(always)]
fn filter_line<S: Sample>(samples: &mut [S], line: Line, strength: u8, limits: Limits) {
    let Line { at, across, .. } = line;
    let before = |by: usize| samples[at - by * across].value();
    let after = |by: usize| samples[at + by * across].value();
    let (p0, p1, q0, q1) = (before(1), before(2), after(0), after(1));
    let Limits { alpha, beta, .. } = limits;
    let is_edge = (p0 - q0).abs() < alpha && (p1 - p0).abs() < beta && (q1 - q0).abs() < beta;
    if strength == 0 || !is_edge {
        return;
    }
    if limits.is_soft {
        let [p, q] = if strength == MOST {
            [(2 * p1 + p0 + q1 + 2) >> 2, (2 * q1 + q0 + p1 + 2) >> 2]
        } else {
            nearer(
                [p0, p1, q0, q1],
                limits.most[usize::from(strength)] + 1,
                limits,
            )
        };
        samples[at - across] = S::of(p);
        samples[at] = S::of(q);
        return;
    }
    let (p2, q2) = (before(3), after(2));
    let is_flat = [(p2 - p0).abs() < beta, (q2 - q0).abs() < beta];
    if strength < MOST {
        let most = limits.most[usize::from(strength)];
        let more = is_flat.map(i32::from);
        let [p, q] = nearer([p0, p1, q0, q1], most + more[0] + more[1], limits);
        let moved = |far: i32, own: i32| {
            own + ((far + ((p0 + q0 + 1) >> 1) - 2 * own) >> 1).clamp(-most, most)
        };
        if is_flat[0] {
            samples[at - 2 * across] = S::of(moved(p2, p1));
        }
        if is_flat[1] {
            samples[at + across] = S::of(moved(q2, q1));
        }
        samples[at - across] = S::of(p);
        samples[at] = S::of(q);
        return;
    }
    let is_close = (p0 - q0).abs() < (alpha >> 2) + 2;
    let (p3, q3) = (before(4), after(3));
    let strong = |[a3, a2, a1, a0]: [i32; 4], [b0, b1]: [i32; 2]| {
        [
            (a2 + 2 * a1 + 2 * a0 + 2 * b0 + b1 + 4) >> 3,
            (a2 + a1 + a0 + b0 + 2) >> 2,
            (2 * a3 + 3 * a2 + a1 + a0 + b0 + 4) >> 3,
        ]
    };
    if is_flat[0] && is_close {
        for (by, value) in (1..).zip(strong([p3, p2, p1, p0], [q0, q1])) {
            samples[at - by * across] = S::of(value);
        }
    } else {
        samples[at - across] = S::of((2 * p1 + p0 + q1 + 2) >> 2);
    }
    if is_flat[1] && is_close {
        for (by, value) in strong([q3, q2, q1, q0], [p0, p1]).into_iter().enumerate() {
            samples[at + by * across] = S::of(value);
        }
    } else {
        samples[at] = S::of((2 * q1 + q0 + p1 + 2) >> 2);
    }
}

/// Both samples at an edge, moved to each other by up to `most`.
#[inline(always)]
fn nearer([p0, p1, q0, q1]: [i32; 4], most: i32, limits: Limits) -> [i32; 2] {
    let by = ((4 * (q0 - p0) + p1 - q1 + 4) >> 3).clamp(-most, most);
    let end = (1 << limits.depth) - 1;
    [(p0 + by).clamp(0, end), (q0 - by).clamp(0, end)]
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
