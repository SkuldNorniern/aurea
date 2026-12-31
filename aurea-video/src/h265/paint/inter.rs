//! Predicts blocks from other pictures (8.5.3.3 of the specification).

use alloc::vec;
use alloc::vec::Vec;

use super::super::map::Unit;
use super::super::slice::Weight;
use super::{Canvas, Painter, put};
use crate::Error;
use crate::common::block::{Look, Source};
use crate::common::lane::{Lane, Samples, Short, Sums, Total};
use crate::common::sample::{How, Sample};
use crate::common::weigh::Lines;

/// Samples from one row to the next around a block.
const STRIDE: usize = 80;
const MOST: usize = 64;
/// Lanes in a row of a block.
const LANES: usize = MOST / 8;
/// Bits of samples before they are weighed.
const BITS: u8 = 14;

/// 64ths of the samples around one, by how many quarters it is behind them.
const LUMA: [[i16; 8]; 4] = [
    [0, 0, 0, 64, 0, 0, 0, 0],
    [-1, 4, -10, 58, 17, -5, 1, 0],
    [-1, 4, -11, 40, 40, -11, 4, -1],
    [0, 1, -5, 17, 58, -10, 4, -1],
];
/// The same by eighths, for chroma.
const CHROMA: [[i16; 4]; 8] = [
    [0, 64, 0, 0],
    [-2, 58, 10, -2],
    [-4, 54, 16, -2],
    [-6, 46, 28, -4],
    [-4, 36, 36, -4],
    [-4, 28, 46, -6],
    [-2, 16, 54, -4],
    [-2, 10, 58, -2],
];

/// Buffers for the steps of a prediction.
pub(super) struct Room<S> {
    edge: Vec<S>,
    /// Rows of a block that is as wide as lanes are.
    wide: Vec<S>,
    /// The rows of eight columns after the first step.
    lines: [Short; MOST + 7],
    /// The predictions from both references, with more bits than samples.
    both: [Vec<Short>; 2],
}

impl<S: Sample> Room<S> {
    pub(super) fn new() -> Self {
        let lanes = || vec![Short::zero(); LANES * MOST];
        Self {
            edge: vec![S::default(); STRIDE * (MOST + 7)],
            wide: vec![S::default(); MOST * MOST],
            lines: [Short::zero(); MOST + 7],
            both: [lanes(), lanes()],
        }
    }
}

/// The sum of samples times their factors, without the lowest `shift` bits.
#[inline(always)]
fn sum<const N: usize>(lanes: &[Short; N], by: [i16; N], shift: u32) -> Short {
    let pair = |at: usize| Sums::of([lanes[at], lanes[at + 1]], [by[at], by[at + 1]]);
    let mut sum = pair(0);
    for at in (2..N).step_by(2) {
        sum = sum.plus(pair(at));
    }
    sum.right(shift)
}

/// The same for bytes, whose sums fit.
#[inline(always)]
fn sum_bytes<const N: usize>(lanes: &[Short; N], by: [i16; N]) -> Short {
    let mut sum = lanes[0].times(by[0]);
    for (lane, by) in lanes.iter().zip(by).skip(1) {
        sum = sum.plus(lane.times(by));
    }
    sum
}

/// Puts a block in lanes, with [`BITS`] of its own.
#[inline]
fn deep<S: Sample, const N: usize>(
    source: Source<'_, S>,
    look: Look,
    taps: &[[i16; N]],
    (edge, lines, out): (&mut [S], &mut [Short; MOST + 7], &mut [Short]),
) {
    let before = N / 2 - 1;
    let more = |part: usize| if part == 0 { (0, 0) } else { (before, N / 2) };
    // as much around it in both directions
    let around = if (look.across, look.down) == (0, 0) {
        (0, 0)
    } else {
        (before, N / 2)
    };
    let (samples, stride) = source.around(look, around, (edge, STRIDE));
    let own = around.0 * stride + around.0;
    let (across, down) = (taps[look.across], taps[look.down]);
    let is_byte = size_of::<S>() == 1;
    let shift = u32::from(source.depth - 8);
    let filter = |samples: &[S], step: usize, by: [i16; N]| {
        let mut lanes = [Short::zero(); N];
        for (at, lane) in lanes.iter_mut().enumerate() {
            if let Some(samples) = samples[at * step..].first_chunk() {
                *lane = S::load(samples);
            }
        }
        if is_byte {
            sum_bytes(&lanes, by)
        } else {
            sum(&lanes, by, shift)
        }
    };
    let rows = more(look.down).0 + look.height + more(look.down).1;
    for from in 0..look.width.div_ceil(8) {
        let out = out[from..].iter_mut().step_by(LANES).take(look.height);
        let first = own + 8 * from;
        match (look.across, look.down) {
            (0, 0) => {
                let up = 1 << (BITS - source.depth);
                for (row, out) in out.enumerate() {
                    let samples = samples[first + row * stride..].first_chunk();
                    *out = samples.map_or(Short::zero(), S::load).times(up);
                }
            }
            (_, 0) => {
                for (row, out) in out.enumerate() {
                    *out = filter(&samples[first + row * stride - before..], 1, across);
                }
            }
            (0, _) => {
                for (row, out) in out.enumerate() {
                    *out = filter(
                        &samples[first + row * stride - before * stride..],
                        stride,
                        down,
                    );
                }
            }
            (_, _) => {
                let first = first - before * stride - before;
                for (row, line) in lines[..rows].iter_mut().enumerate() {
                    *line = filter(&samples[first + row * stride..], 1, across);
                }
                for (out, lines) in out.zip(lines.windows(N)) {
                    if let Some(lines) = lines.first_chunk() {
                        *out = sum(lines, down, 6);
                    }
                }
            }
        }
    }
}

/// Predicts a block between samples in one direction, without other steps.
#[inline]
fn straight<S: Sample, const N: usize>(
    source: Source<'_, S>,
    look: Look,
    taps: &[[i16; N]],
    edge: &mut [S],
    (out, stride): (&mut [S], usize),
) {
    // 128ths of eight, of which those of chroma are the ones in the middle
    let mut by = [0; 8];
    let part = look.across.max(look.down);
    for (by, tap) in by[4 - N / 2..].iter_mut().zip(taps[part]) {
        *by = 2 * tap;
    }
    let (samples, from) = source.around(look, (3, 4), (edge, STRIDE));
    let own = 3 * from + 3;
    let (first, step) = if look.down == 0 {
        (own - 3, 1)
    } else {
        (own - 3 * from, from)
    };
    let how = How {
        mean: false,
        depth: source.depth,
    };
    let out = out.chunks_mut(stride).take(look.height);
    let out = out.map(|row| &mut row[..look.width]);
    let lines = Lines {
        samples: &samples[first..],
        stride: from,
        step,
    };
    S::between(lines, by, how, out);
}

impl<S: Sample> Painter<'_, S> {
    /// Predicts a block of all planes.
    pub(super) fn predict(
        &mut self,
        out: &mut Canvas<'_, S>,
        unit: &Unit,
        [x, y, width, height]: [u16; 4],
    ) -> Result<(), Error> {
        let read = self.read;
        let slice = &read.slices[unit.slice as usize];
        let motion = read.map.motion((x / 4).into(), (y / 4).into());
        for plane in 0..read.sequence.planes() {
            let (across, down) = read.sequence.shifts(plane);
            let place = (usize::from(x) >> across, usize::from(y) >> down);
            let size = (usize::from(width) >> across, usize::from(height) >> down);
            let mut count = 0;
            let mut weights = [Weight::default(); 2];
            let mut looks = [None; 2];
            for list in 0..2 {
                if !motion.has(list) {
                    continue;
                }
                let planes = self.references[usize::from(motion.slots[list])].as_deref();
                let (samples, stride) = planes.ok_or(Error::Damaged)?.plane(plane);
                let source = Source {
                    samples,
                    stride,
                    size: read.size(plane),
                    depth: read.sequence.depth(plane),
                };
                let vector = motion.vectors[list];
                // chroma has parts of eighths
                let part = |value: i16, shift: u8| {
                    if plane == 0 {
                        (
                            i32::from(value) >> 2,
                            usize::from(value.cast_unsigned() & 3),
                        )
                    } else {
                        let value = i32::from(value) << (1 - shift);
                        (value >> 3, (value & 7) as usize)
                    }
                };
                let (right, across) = part(vector.x, across);
                let (below, down) = part(vector.y, down);
                let look = Look {
                    x: place.0 as i32 + right,
                    y: place.1 as i32 + below,
                    across,
                    down,
                    width: size.0,
                    height: size.1,
                };
                if let Some(all) = &slice.header.weights {
                    weights[count] = all.of[list][motion.refs[list] as usize][plane];
                }
                looks[count] = Some((source, look));
                count += 1;
            }
            let rows = &mut out.planes[plane];
            let at = rows.at(place.0, place.1);
            let to = (&mut rows.samples[at..], rows.stride);
            let [Some(first), second] = looks else {
                return Err(Error::Damaged);
            };
            let all = slice.header.weights.as_ref();
            let weights = all.map(|all| (weights, all.shifts[usize::from(plane > 0)]));
            self.block(plane, (first, second), weights, to);
        }
        Ok(())
    }

    /// Predicts a block of a plane.
    fn block(
        &mut self,
        plane: usize,
        (first, second): (From<'_, S>, Option<From<'_, S>>),
        weights: Option<([Weight; 2], u32)>,
        to: (&mut [S], usize),
    ) {
        let look = first.1;
        if second.is_none() && weights.is_none() {
            if (look.across, look.down) == (0, 0) {
                let (samples, stride) = first.0.around(look, (0, 0), (&mut self.room.edge, STRIDE));
                for (out, from) in
                    to.0.chunks_mut(to.1)
                        .zip(samples.chunks(stride))
                        .take(look.height)
                {
                    copy(&from[..look.width], &mut out[..look.width]);
                }
                return;
            }
            if look.across == 0 || look.down == 0 {
                self.straight(plane, first, to);
                return;
            }
        }
        for (from, at) in [Some(first), second].into_iter().flatten().zip(0..) {
            let Room {
                edge, lines, both, ..
            } = &mut self.room;
            let into = (edge.as_mut_slice(), &mut *lines, both[at].as_mut_slice());
            if plane == 0 {
                deep(from.0, from.1, &LUMA, into);
            } else {
                deep(from.0, from.1, &CHROMA, into);
            }
        }
        let depth = first.0.depth;
        let most = Short::all(S::most(depth).cast_signed());
        let rows = to.0.chunks_mut(to.1).take(look.height);
        let rows = rows.map(|row| &mut row[..look.width]);
        let [one, other] = &self.room.both;
        let shift = u32::from(BITS - depth);
        let store = |sum: Short, out: &mut [S]| put(sum.within(Short::zero(), most), out);
        let lanes = one.chunks(LANES).zip(other.chunks(LANES)).zip(rows);
        let mix = Mix::of(weights, second.is_some(), shift);
        for ((one, other), out) in lanes {
            for ((&one, &other), out) in one.iter().zip(other).zip(out.chunks_mut(8)) {
                store(mix.sum(one, other), out);
            }
        }
    }

    fn straight(&mut self, plane: usize, (source, look): From<'_, S>, to: (&mut [S], usize)) {
        let Room { edge, wide, .. } = &mut self.room;
        let mut run = |look: Look, to: (&mut [S], usize)| {
            if plane == 0 {
                straight(source, look, &LUMA, edge, to);
            } else {
                straight(source, look, &CHROMA, edge, to);
            }
        };
        if look.width == 4 || look.width.is_multiple_of(8) {
            run(look, to);
            return;
        }
        let whole = Look {
            width: look.width.next_multiple_of(8),
            ..look
        };
        run(whole, (wide, MOST));
        for (out, from) in
            to.0.chunks_mut(to.1)
                .zip(wide.chunks(MOST))
                .take(look.height)
        {
            copy(&from[..look.width], &mut out[..look.width]);
        }
    }
}

type From<'a, S> = (Source<'a, S>, Look);

#[inline(always)]
fn copy<S: Sample>(from: &[S], out: &mut [S]) {
    out.copy_from_slice(from);
}

/// How predictions become samples.
#[derive(Clone, Copy)]
enum Mix {
    One(u32),
    Mean(u32),
    /// The factors, what is added before and after bits are taken away, and how many.
    Sum([i16; 2], [i32; 2], u32),
}

impl Mix {
    fn of(weights: Option<([Weight; 2], u32)>, is_both: bool, shift: u32) -> Self {
        match weights {
            None if is_both => Self::Mean(shift + 1),
            None => Self::One(shift),
            Some(([one, other], bits)) if is_both => {
                let shift = shift + bits;
                let more = (one.more + other.more + 1) << shift;
                Self::Sum([one.by as i16, other.by as i16], [more, 0], shift + 1)
            }
            Some(([one, _], bits)) => {
                let shift = shift + bits;
                Self::Sum([one.by as i16, 0], [1 << shift >> 1, one.more], shift)
            }
        }
    }

    #[inline(always)]
    fn sum(self, one: Short, other: Short) -> Short {
        const MOST: i32 = i16::MAX as i32;
        match self {
            Self::One(shift) => one.round(shift, 0),
            Self::Mean(shift) => one.sum(other, MOST).round(shift, 0),
            Self::Sum(by, [before, after], shift) => {
                let sum = Sums::of([one, other], by).more(before).right(shift);
                sum.sum(Short::all(after as i16), MOST)
            }
        }
    }
}
