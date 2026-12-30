//! Prediction from other pictures (8.4.2 of the specification).

use alloc::vec;
use alloc::vec::Vec;

use super::transform::Spot;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::sample::{How, Sample, by_eight};
use crate::common::weigh::Lines;

/// Samples before and after one that sums look at.
const BEFORE: usize = 3;
const AROUND: usize = 7;
/// Samples from one row to the next in [`Room`].
const STRIDE: usize = 32;
const ROWS: usize = 16 + AROUND;

/// Sums between two samples, of 128.
const HALF: [i16; 8] = [0, 4, -20, 80, 80, -20, 4, 0];

/// Buffers for the steps of a prediction.
pub(super) struct Room<S> {
    edge: Vec<S>,
    /// Sums that are not rounded yet.
    sums: Vec<i32>,
    lanes: Vec<Short>,
    /// The predictions from both references.
    pub(super) both: [Vec<S>; 2],
}

impl<S: Sample> Room<S> {
    pub(super) fn new() -> Self {
        let samples = || vec![S::default(); STRIDE * ROWS];
        Self {
            edge: samples(),
            sums: vec![0; STRIDE * ROWS],
            lanes: vec![Short::zero(); 2 * ROWS],
            both: [samples(), samples()],
        }
    }
}

/// Where a block is in [`Room::both`].
pub(super) const ROOM: Spot = Spot {
    at: 0,
    stride: STRIDE,
};

/// A plane of a picture, or of one of its fields, to predict from.
#[derive(Clone, Copy)]
pub(super) struct From<'a, S> {
    pub(super) samples: &'a [S],
    pub(super) stride: usize,
    /// Its columns and rows.
    pub(super) size: (usize, usize),
    pub(super) depth: u8,
}

/// Where the samples of a block are: whole ones, and parts of one behind them.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) across: usize,
    pub(super) down: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

impl<'a, S: Sample> From<'a, S> {
    /// The samples around a block, `before` and `after` it. Beyond the ends of the picture its last
    /// ones go on.
    #[inline(always)]
    fn around<'b>(
        &self,
        look: Look,
        (before, after): (usize, usize),
        edge: &'b mut [S],
    ) -> (&'b [S], usize)
    where
        'a: 'b,
    {
        let (x, y) = (look.x - before as i32, look.y - before as i32);
        // whole lanes are read
        let width = look.width.next_multiple_of(8) + before + after;
        let height = look.height + before + after;
        let fits = |at: i32, len: usize, end: usize| at >= 0 && at as usize + len <= end;
        if fits(x, width, self.size.0) && fits(y, height, self.size.1) {
            return (
                &self.samples[y as usize * self.stride + x as usize..],
                self.stride,
            );
        }
        let clamped = |at: i32, by: usize, end: usize| {
            at.saturating_add(by as i32).clamp(0, end as i32 - 1) as usize
        };
        for (row, out) in edge.chunks_mut(STRIDE).take(height).enumerate() {
            let row = &self.samples[clamped(y, row, self.size.1) * self.stride..];
            for (column, out) in out[..width].iter_mut().enumerate() {
                *out = row[clamped(x, column, self.size.0)];
            }
        }
        (edge, STRIDE)
    }
}

/// The rows of a block.
#[inline(always)]
fn rows<S>(out: &mut [S], spot: Spot, look: Look) -> impl Iterator<Item = &mut [S]> {
    let rows = out[spot.at..].chunks_mut(spot.stride).take(look.height);
    rows.map(move |row| &mut row[..look.width])
}

/// Predicts luma, with vectors in quarters of samples.
pub(super) fn luma<S: Sample>(
    from: From<'_, S>,
    look: Look,
    (out, spot): (&mut [S], Spot),
    room: &mut Room<S>,
) {
    let Room {
        edge, sums, lanes, ..
    } = room;
    if (look.across, look.down) == (0, 0) {
        let (samples, stride) = from.around(look, (0, 0), edge);
        for (out, row) in rows(out, spot, look).zip(samples.chunks(stride)) {
            copy(row, out);
        }
        return;
    }
    let (samples, stride) = from.around(look, (BEFORE, AROUND - BEFORE), edge);
    let own = BEFORE * stride + BEFORE;
    let lines = |at: usize, step: usize| Lines {
        samples: &samples[at..],
        stride,
        step,
    };
    let how = |mean: bool| How {
        mean,
        depth: from.depth,
    };
    // sums across at a row, or down at a column
    let across = |row: usize| lines(own + row * stride - BEFORE, 1);
    let down = |column: usize| lines(own + column - BEFORE * stride, stride);
    match (look.across, look.down) {
        (2, 0) => S::between(across(0), HALF, how(false), rows(out, spot, look)),
        (0, 2) => S::between(down(0), HALF, how(false), rows(out, spot, look)),
        (x, 0) => {
            S::between(across(0), HALF, how(false), rows(out, spot, look));
            average(&samples[own + x / 2..], stride, rows(out, spot, look));
        }
        (0, y) => {
            S::between(down(0), HALF, how(false), rows(out, spot, look));
            average(
                &samples[own + y / 2 * stride..],
                stride,
                rows(out, spot, look),
            );
        }
        (2, _) | (_, 2) => {
            // two samples before and above
            let first = &samples[own - 2 * stride - 2..];
            if from.depth == 8 {
                between(first, stride, lanes, rows(out, spot, look));
            } else {
                between_deep(first, stride, look, sums, (out, spot), from.depth);
            }
            match (look.across, look.down) {
                (2, 2) => {}
                (2, y) => S::between(across(y / 2), HALF, how(true), rows(out, spot, look)),
                (x, _) => S::between(down(x / 2), HALF, how(true), rows(out, spot, look)),
            }
        }
        (x, y) => {
            S::between(across(y / 2), HALF, how(false), rows(out, spot, look));
            S::between(down(x / 2), HALF, how(true), rows(out, spot, look));
        }
    }
}

/// Copies 16 samples or fewer. Those of so many are copied without a call.
#[inline(always)]
fn copy<S: Sample>(from: &[S], out: &mut [S]) {
    #[inline(always)]
    fn some<S: Sample, const N: usize>(from: &[S], out: &mut [S]) {
        if let (Some(from), Some(out)) = (from.first_chunk::<N>(), out.first_chunk_mut::<N>()) {
            *out = *from;
        }
    }
    match out.len() {
        16 => some::<_, 16>(from, out),
        8 => some::<_, 8>(from, out),
        4 => some::<_, 4>(from, out),
        2 => some::<_, 2>(from, out),
        _ => out.copy_from_slice(&from[..out.len()]),
    }
}

/// The means of samples and what is there.
#[inline(always)]
fn average<'a, S: Sample>(samples: &[S], stride: usize, out: impl Iterator<Item = &'a mut [S]>) {
    for (row, out) in samples.chunks(stride).zip(out) {
        for (from, out) in row.chunks(8).zip(out.chunks_mut(8)) {
            let from = from.first_chunk().map_or(Short::zero(), S::load);
            by_eight(out, |out| {
                let sum = S::load(out).plus(from).plus(Short::all(1));
                S::store(sum.part::<1>(), out);
            });
        }
    }
}

/// Samples between four others, of a byte each.
#[inline(always)]
fn between<'a, S: Sample>(
    samples: &[S],
    stride: usize,
    lanes: &mut [Short],
    out: impl Iterator<Item = &'a mut [S]>,
) {
    let mut out: Vec<_> = out.collect();
    let (width, height) = (out[0].len(), out.len());
    for from in (0..width).step_by(8) {
        for (row, sum) in lanes[..height + 5].iter_mut().enumerate() {
            let row = &samples[row * stride + from..];
            let lane = |at: usize| row[at..].first_chunk().map_or(Short::zero(), S::load);
            let outer = lane(0).plus(lane(5));
            let next = lane(1).plus(lane(4));
            let inner = lane(2).plus(lane(3));
            *sum = outer.minus(next.times(5)).plus(inner.times(20));
        }
        for (row, out) in out.iter_mut().enumerate() {
            const MOST: i32 = i16::MAX as i32;
            let lane = |at: usize| lanes[row + at];
            let outer = lane(0).plus(lane(5));
            let next = lane(1).plus(lane(4));
            let inner = lane(2).plus(lane(3));
            // sixteenths of the sum, which would not fit. At the ends it is beyond any sample
            let part = outer.minus(next).right::<2>();
            let part = part.minus(next).sum(inner, MOST).right::<2>().plus(inner);
            let value = part.plus(Short::all(32)).right::<6>();
            let value = value.within(Short::zero(), Short::all(255));
            by_eight(&mut out[from..], |out| S::store(value, out));
        }
    }
}

/// [`between`] for deeper samples.
#[inline(always)]
fn between_deep<S: Sample>(
    samples: &[S],
    stride: usize,
    look: Look,
    sums: &mut [i32],
    (out, spot): (&mut [S], Spot),
    depth: u8,
) {
    let sum = |[a, b, c, d, e, f]: [i32; 6]| a + f - 5 * (b + e) + 20 * (c + d);
    let lines = samples.chunks(stride).zip(sums.chunks_mut(STRIDE));
    for (row, sums) in lines.take(look.height + 5) {
        for (at, out) in sums[..look.width].iter_mut().enumerate() {
            *out = sum([0, 1, 2, 3, 4, 5].map(|tap| row[at + tap].value()));
        }
    }
    let most = i32::from(S::most(depth));
    for (row, out) in rows(out, spot, look).enumerate() {
        for (at, out) in out.iter_mut().enumerate() {
            let value = sum([0, 1, 2, 3, 4, 5].map(|tap| sums[(row + tap) * STRIDE + at]));
            *out = S::of(((value + 512) >> 10).clamp(0, most));
        }
    }
}

/// Predicts chroma, with vectors in eighths of samples.
pub(super) fn chroma<S: Sample>(
    from: From<'_, S>,
    look: Look,
    (out, spot): (&mut [S], Spot),
    room: &mut Room<S>,
) {
    let (samples, stride) = from.around(look, (0, 1), &mut room.edge);
    if (look.across, look.down) == (0, 0) {
        for (out, row) in rows(out, spot, look).zip(samples.chunks(stride)) {
            copy(row, out);
        }
        return;
    }
    let (x, y) = (look.across as i16, look.down as i16);
    let by = [(8 - x) * (8 - y), x * (8 - y), (8 - x) * y, x * y];
    let lines = samples.chunks(stride).zip(samples[stride..].chunks(stride));
    for (out, (row, below)) in rows(out, spot, look).zip(lines) {
        // sums of 16 bits have no place for more
        if from.depth > 10 {
            for (at, out) in out.iter_mut().enumerate() {
                let four = [row[at], row[at + 1], below[at], below[at + 1]];
                let sum: i32 = four
                    .iter()
                    .zip(by)
                    .map(|(it, by)| it.value() * i32::from(by))
                    .sum();
                *out = S::of((sum + 32) >> 6);
            }
            continue;
        }
        let lane = |row: &[S], at: usize| row[at..].first_chunk().map_or(Short::zero(), S::load);
        let four = [lane(row, 0), lane(row, 1), lane(below, 0), lane(below, 1)];
        let [a, b, c, d] = four;
        let sum = a.times(by[0]).plus(b.times(by[1]));
        let sum = sum.plus(c.times(by[2])).plus(d.times(by[3]));
        let value = sum.plus(Short::all(32)).part::<6>();
        let mut whole = [S::default(); 8];
        S::store(value, &mut whole);
        copy(&whole, out);
    }
}

/// How two predictions make one, or one is changed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Mix {
    pub(super) by: [i32; 2],
    /// Added at the end.
    pub(super) more: i32,
    /// Bits of the factors after the point.
    pub(super) shift: u32,
}

/// The mean of both predictions in `room`, or their sum by `mix`.
pub(super) fn mix_both<S: Sample>(
    room: &Room<S>,
    look: Look,
    out: (&mut [S], Spot),
    mix: Option<Mix>,
    depth: u8,
) {
    let [first, second] = &room.both;
    let lane = |samples: &[S], row: usize, at: usize| {
        let samples = samples[row * STRIDE + at..].first_chunk();
        samples.map_or(Short::zero(), S::load)
    };
    let Some(Mix { by, more, shift }) = mix else {
        change(look, out, |_, row, at| {
            let sum = lane(first, row, at).plus(lane(second, row, at));
            sum.plus(Short::all(1)).part::<1>()
        });
        return;
    };
    let by = by.map(|by| Short::all(by as i16));
    let (more, most) = (Short::all(more as i16), Short::all(S::most(depth) as i16));
    change(look, out, |_, row, at| {
        let both = [lane(first, row, at), lane(second, row, at)];
        let sum = Short::blend(both, by, 0, shift + 1);
        sum.sum(more, i16::MAX.into()).within(Short::zero(), most)
    });
}

/// Changes a prediction by `mix`.
pub(super) fn weigh<S: Sample>(
    look: Look,
    out: (&mut [S], Spot),
    Mix { by, more, shift }: Mix,
    depth: u8,
) {
    let by = [Short::all(by[0] as i16), Short::zero()];
    let (more, most) = (Short::all(more as i16), Short::all(S::most(depth) as i16));
    change(look, out, |samples, _, _| {
        let value = Short::blend([samples, Short::zero()], by, 0, shift);
        value.sum(more, i16::MAX.into()).within(Short::zero(), most)
    });
}

/// Puts what `of` gives for the samples there, a row and a column, for each eight of a block.
#[inline(always)]
fn change<S: Sample>(
    look: Look,
    (out, spot): (&mut [S], Spot),
    of: impl Fn(Short, usize, usize) -> Short,
) {
    for (row, out) in rows(out, spot, look).enumerate() {
        for (at, out) in out.chunks_mut(8).enumerate() {
            let mut whole = [S::default(); 8];
            copy(out, &mut whole[..out.len()]);
            let there = S::load(&whole);
            S::store(of(there, row, 8 * at), &mut whole);
            copy(&whole, out);
        }
    }
}
