//! Smooths the lines of an edge, eight at once (8.7.2.3 and 8.7.2.4).

mod bytes;

use core::array;

use super::line;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::sample::Sample;

/// The strongest, between macroblocks that are not predicted from others.
pub(super) const MOST: u8 = 4;

/// The most bits of samples whose sums fit in lanes.
const DEEPEST: u8 = 12;

/// A line of samples across an edge.
#[derive(Clone, Copy)]
pub(super) struct Line {
    /// The first sample behind the edge.
    pub(super) at: usize,
    /// From one sample to the next, away from the edge.
    pub(super) across: usize,
    /// From one line to the next.
    pub(super) along: usize,
}

/// From which differences on an edge is one of the picture.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) alpha: i32,
    pub(super) beta: i32,
    /// How far samples may move, by strength.
    pub(super) most: [i32; 4],
    pub(super) is_soft: bool,
    pub(super) depth: u8,
}

/// The four samples before an edge and the four after it.
type Around = [Short; 8];

/// How eight lines are smoothed.
#[derive(Clone, Copy)]
struct Eight {
    limits: Limits,
    /// How far samples may move, below 0 for lines that stay as they are. `None` for the strongest.
    most: Option<Short>,
}

/// Smooths an edge of four parts with so many lines each, 2 or 4. All parts are of the strongest, or
/// none.
#[inline]
pub(super) fn filter<S: Sample>(
    samples: &mut [S],
    line: Line,
    lines: usize,
    strengths: [u8; 4],
    limits: Limits,
) {
    if limits.alpha == 0 || limits.beta == 0 || strengths == [0; 4] {
        return;
    }
    let from = |at: usize| Line {
        at: line.at + at * line.along,
        ..line
    };
    if limits.depth > DEEPEST {
        for at in 0..4 * lines {
            line::smooth(samples, from(at), strengths[at / lines], limits);
        }
        return;
    }
    let move_by = strengths.map(|strength| match strength {
        0 => -1,
        1..MOST => limits.most[usize::from(strength)] as i16,
        _ => 0,
    });
    if strengths[0] < MOST
        && let Some(samples) = S::bytes_mut(samples)
    {
        bytes::filter(samples, line, lines, move_by, limits);
        return;
    }
    for first in (0..4 * lines).step_by(8) {
        let by: [u16; 8] = array::from_fn(|at| move_by[(first + at) / lines].cast_unsigned());
        let how = Eight {
            limits,
            most: (strengths[0] < MOST).then(|| <Short as Samples>::load(&by)),
        };
        if line.along == 1 {
            rows(samples, from(first), how);
        } else {
            columns(samples, from(first), how);
        }
    }
}

/// Eight lines from one row to the next.
#[inline(always)]
fn rows<S: Sample>(samples: &mut [S], line: Line, how: Eight) {
    // a soft edge may have only two rows before it
    let reach = if how.limits.is_soft { 2 } else { 4 };
    let window = &mut samples[line.at - reach * line.across..];
    let window = &mut window[..(2 * reach - 1) * line.across + 8];
    let mut around = [Short::zero(); 8];
    for (row, lane) in window.chunks(line.across).zip(&mut around[4 - reach..]) {
        *lane = row.first_chunk().map_or(Short::zero(), S::load);
    }
    let Some(around) = how.smoothed(around) else {
        return;
    };
    let changed = reach - 1;
    let out = window.chunks_mut(line.across).skip(1).take(2 * changed);
    for (row, lane) in out.zip(&around[4 - changed..]) {
        if let Some(row) = row.first_chunk_mut() {
            S::store(*lane, row);
        }
    }
}

/// Eight lines that are rows.
#[inline(always)]
fn columns<S: Sample>(samples: &mut [S], line: Line, how: Eight) {
    let window = &mut samples[line.at - 4..][..7 * line.along + 8];
    let mut lanes = [Short::zero(); 8];
    for (row, lane) in window.chunks(line.along).zip(&mut lanes) {
        *lane = row.first_chunk().map_or(Short::zero(), S::load);
    }
    let Some(around) = how.smoothed(Lane::turned(lanes)) else {
        return;
    };
    let lanes = Lane::turned(around);
    for (row, lane) in window.chunks_mut(line.along).zip(lanes) {
        if let Some(row) = row.first_chunk_mut() {
            S::store(lane, row);
        }
    }
}

#[inline(always)]
fn both(one: Short, other: Short) -> Short {
    one.pick(other, Short::zero())
}

/// Half or less of a sum, rounded.
#[inline(always)]
fn part<const N: i32>(sum: Short) -> Short {
    sum.plus(Short::all(1 << N >> 1)).part::<N>()
}

impl Eight {
    /// The samples with the edge smoothed, `None` when none change.
    #[inline(always)]
    fn smoothed(self, around: Around) -> Option<Around> {
        let limits = self.limits;
        let [_, _, p1, p0, q0, q1, _, _] = around;
        let beyond = Short::all(limits.beta as i16 - 1);
        let mut same = p0.apart(q0).above(Short::all(limits.alpha as i16 - 1));
        same = same.or(p1.apart(p0).above(beyond));
        same = same.or(q1.apart(q0).above(beyond));
        if let Some(most) = self.most {
            same = same.or(Short::zero().above(most));
        }
        if same.every() {
            return None;
        }
        let new = match self.most {
            Some(most) => self.weak(around, most),
            None => self.strong(around),
        };
        Some(array::from_fn(|at| same.pick(around[at], new[at])))
    }

    /// Whether samples further away are close to the ones at the edge, on each side.
    #[inline(always)]
    fn flat(self, [_, p2, _, p0, q0, _, q2, _]: Around) -> [Short; 2] {
        let beta = Short::all(self.limits.beta as i16);
        [beta.above(p2.apart(p0)), beta.above(q2.apart(q0))]
    }

    #[inline(always)]
    fn weak(self, around: Around, most: Short) -> Around {
        let [p3, p2, p1, p0, q0, q1, q2, q3] = around;
        let zero = Short::zero();
        let end = Short::all((1 << self.limits.depth) - 1);
        let flat = self.flat(around);
        let far = if self.limits.is_soft {
            most.plus(Short::all(1))
        } else {
            // all bits are one below 0
            most.minus(flat[0]).minus(flat[1])
        };
        let by = q0.minus(p0).times(4).plus(p1).minus(q1);
        let by = by.plus(Short::all(4)).right::<3>();
        let by = by.within(zero.minus(far), far);
        let nearer = [p0.plus(by), q0.minus(by)].map(|lane| lane.within(zero, end));
        if self.limits.is_soft {
            return [p3, p2, p1, nearer[0], nearer[1], q1, q2, q3];
        }
        let middle = part::<1>(p0.plus(q0));
        let moved = |far: Short, own: Short, flat: Short| {
            let by = far.plus(middle).minus(own.plus(own)).right::<1>();
            flat.pick(own.plus(by.within(zero.minus(most), most)), own)
        };
        let next = [moved(p2, p1, flat[0]), moved(q2, q1, flat[1])];
        [p3, p2, next[0], nearer[0], nearer[1], next[1], q2, q3]
    }

    #[inline(always)]
    fn strong(self, around: Around) -> Around {
        let [p3, p2, p1, p0, q0, q1, q2, q3] = around;
        let small = |next: Short, own: Short, other: Short| {
            part::<2>(next.plus(next).plus(own).plus(other))
        };
        let (p, q) = (small(p1, p0, q1), small(q1, q0, p1));
        if self.limits.is_soft {
            return [p3, p2, p1, p, q, q1, q2, q3];
        }
        let close = Short::all((self.limits.alpha as i16 >> 2) + 2).above(p0.apart(q0));
        let side = |[a3, a2, a1, a0]: [Short; 4], [b0, b1]: [Short; 2], less: Short, flat| {
            let is_all = both(flat, close);
            let three = a1.plus(a0).plus(b0);
            let four = three.plus(a2);
            let first = part::<3>(three.plus(three).plus(a2).plus(b1));
            let last = part::<3>(a3.plus(a2).plus(a3).plus(a2).plus(four));
            [
                is_all.pick(last, a2),
                is_all.pick(part::<2>(four), a1),
                is_all.pick(first, less),
            ]
        };
        let flat = self.flat(around);
        let before = side([p3, p2, p1, p0], [q0, q1], p, flat[0]);
        let after = side([q3, q2, q1, q0], [p0, p1], q, flat[1]);
        [
            p3, before[0], before[1], before[2], after[2], after[1], after[0], q3,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_smooth_as_single_lines_do() {
        let mut state = 7_u32;
        for round in 0..4000 {
            let mut next = |below: u32| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 12) % below
            };
            let depth = [8, 10, 12][round % 3];
            let more = depth - 8;
            // mostly close to each other
            let from = next(200);
            let near = 2 + next(24);
            let samples: [u16; 256] =
                array::from_fn(|_| ((from + next(near)) << more | next(1 << more)) as u16);
            let limits = Limits {
                alpha: (next(256) as i32) << more,
                beta: (next(19) as i32) << more,
                most: [0, 1, 2, 4].map(|by| (by * next(6) as i32) << more),
                is_soft: next(3) == 0,
                depth,
            };
            let strengths = if next(3) == 0 {
                [MOST; 4]
            } else {
                array::from_fn(|_| next(4) as u8)
            };
            let lines = if limits.is_soft { 2 } else { 4 };
            for (across, along) in [(1, 16), (16, 1)] {
                let line = Line {
                    at: 8 * across,
                    across,
                    along,
                };
                let single = |samples: &mut [u16]| {
                    for at in 0..4 * lines {
                        let line = Line {
                            at: line.at + at * along,
                            ..line
                        };
                        line::smooth(samples, line, strengths[at / lines], limits);
                    }
                };
                let mut own = samples;
                filter(&mut own, line, lines, strengths, limits);
                let mut want = samples;
                single(&mut want);
                assert_eq!(own, want);
                if depth == 8 {
                    let mut own = samples.map(|sample| sample as u8);
                    filter(&mut own, line, lines, strengths, limits);
                    assert_eq!(own.map(u16::from), want);
                }
            }
        }
    }
}
