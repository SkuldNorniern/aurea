//! Prediction from other pictures (8.5.2 of the specification).

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use super::block::{Cell, Vector};
use super::sample::Sample;
use super::tables::taps::TAPS;
use super::transform::by_eight;
use crate::common::lane::{Samples, Short};
use crate::common::window::Window;
use crate::frame::Planes;

/// Samples before and after one that filters look at.
const BEFORE: usize = 3;
const AFTER: usize = 4;
/// Samples from one row to the next in [`Room`], and how many rows there are.
const STRIDE: usize = 80;
const ROWS: usize = 64 + BEFORE + AFTER;
/// Rows of the first pass from a picture of another size: up to five times as many.
const SCALED_ROWS: usize = (63_usize * 80).div_ceil(16) + 8;

/// A picture that others are predicted from.
pub(super) struct Reference<S> {
    pub(super) planes: Arc<Planes<S>>,
    pub(super) size: (u32, u32),
    /// How large it is beside the frame, across and down, in 16384ths.
    scale: (i64, i64),
}

impl<S: Sample> Reference<S> {
    /// `None` if a frame of size `own` can't be predicted from it.
    pub(super) fn new(planes: Arc<Planes<S>>, size: (u32, u32), own: (u32, u32)) -> Option<Self> {
        let scale = |from: u32, to: u32| {
            let near =
                2 * u64::from(to) >= u64::from(from) && u64::from(to) <= 16 * u64::from(from);
            near.then(|| (i64::from(from) << 14) / i64::from(to))
        };
        Some(Self {
            planes,
            size,
            scale: (scale(size.0, own.0)?, scale(size.1, own.1)?),
        })
    }

    fn plane(&self, plane: usize, shifts: (u8, u8)) -> From<'_, S> {
        let (samples, stride) = self.planes.plane(plane);
        From {
            samples,
            stride,
            last: (
                self.size.0.div_ceil(1 << shifts.0) as i32 - 1,
                self.size.1.div_ceil(1 << shifts.1) as i32 - 1,
            ),
        }
    }
}

/// A plane to predict from.
#[derive(Clone, Copy)]
struct From<'a, S> {
    samples: &'a [S],
    stride: usize,
    /// Its last column and row. The samples there go on for ever.
    last: (i32, i32),
}

/// Buffers for the steps of a prediction.
pub(super) struct Room<S> {
    edge: Vec<S>,
    middle: Vec<S>,
}

impl<S: Sample> Room<S> {
    pub(super) fn new() -> Self {
        Self {
            edge: vec![S::default(); STRIDE * ROWS],
            middle: vec![S::default(); STRIDE * SCALED_ROWS],
        }
    }
}

/// A part of a plane that is predicted at once.
#[derive(Clone, Copy)]
pub(super) struct Area {
    pub(super) plane: usize,
    pub(super) shifts: (u8, u8),
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) width: usize,
    pub(super) height: usize,
    /// Which 4 by 4 samples of a small block it is.
    pub(super) part: usize,
}

/// The block that an area is in.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub(super) column: usize,
    pub(super) row: usize,
    /// Cells of the picture.
    pub(super) columns: usize,
    pub(super) rows: usize,
}

/// How samples are taken from a plane.
#[derive(Clone, Copy)]
struct Look {
    /// Where the first one is.
    x: i32,
    y: i32,
    /// 16ths of a sample after it.
    across: usize,
    down: usize,
    filter: u8,
    depth: u8,
    /// The second prediction, which is averaged with the first.
    second: bool,
}

/// Predicts an area from one reference. `second` for the mean with what is there.
pub(super) fn predict<S: Sample>(
    out: &mut Window<'_, S>,
    area: Area,
    (cell, place): (&Cell, Place),
    (reference, at): (&Reference<S>, usize),
    depth: u8,
    room: &mut Room<S>,
) {
    let vector = vector(cell, area, at);
    let (down, across) = clamped(vector, area.shifts, cell, place);
    let from = reference.plane(area.plane, area.shifts);
    let mut look = Look {
        x: area.x as i32 + (across >> 4),
        y: area.y as i32 + (down >> 4),
        across: (across & 15) as usize,
        down: (down & 15) as usize,
        filter: cell.filter,
        depth,
        second: at > 0,
    };
    const SAME: i64 = 1 << 14;
    if reference.scale == (SAME, SAME) {
        plain(out, area, from, look, room);
        return;
    }
    let ways = [
        (area.x, area.shifts.0, across, reference.scale.0),
        (area.y, area.shifts.1, down, reference.scale.1),
    ];
    let [(x, step_x), (y, step_y)] = ways.map(|(at, shift, by, scale)| {
        let scaled = |value: i64| ((value * scale) >> 14) as i32;
        let base = scaled(at as i64) << 4;
        let part = scaled(16 * ((at << shift) as i64)) & 15;
        (base + scaled(by.into()) + part, scaled(16) as usize)
    });
    (look.x, look.across) = (x >> 4, (x & 15) as usize);
    (look.y, look.down) = (y >> 4, (y & 15) as usize);
    scaled(out, area, from, look, (step_x, step_y), room);
}

/// The vector of an area. Chroma of a small block takes the mean of those it covers.
fn vector(cell: &Cell, area: Area, at: usize) -> Vector {
    let vectors = &cell.vectors[at];
    if area.plane == 0 || !cell.size.is_small() {
        return vectors[area.part];
    }
    let mean = |parts: &[usize]| {
        let half = parts.len() as i32 / 2;
        let of = |way: fn(&Vector) -> i16| {
            let sum: i32 = parts
                .iter()
                .map(|&part| i32::from(way(&vectors[part])))
                .sum();
            let sum = if sum < 0 { sum - half } else { sum + half };
            (sum / parts.len() as i32) as i16
        };
        Vector {
            down: of(|vector| vector.down),
            across: of(|vector| vector.across),
        }
    };
    let part = area.part;
    match area.shifts {
        (0, 0) => vectors[part],
        (0, _) => mean(&[part, part + 2]),
        (_, 0) => mean(&[part, part + 1]),
        _ => mean(&[0, 1, 2, 3]),
    }
}

/// How far an area moves down and across in 16ths of its samples, not much further than out of the
/// picture.
fn clamped(vector: Vector, shifts: (u8, u8), cell: &Cell, place: Place) -> (i32, i32) {
    let (across, down) = cell.size.cells();
    let limit = |value: i16, shift: u8, at: usize, len: usize, end: usize| {
        let (at, len, end) = (at as i32, len as i32, end as i32);
        let reach = (4 + ((8 * len) >> shift)) << 4;
        let first = (-(at * 128) >> shift) - reach;
        let last = (((end - len - at) * 128) >> shift) + reach - 16;
        ((2 * i32::from(value)) >> shift).clamp(first, last.max(first))
    };
    (
        limit(vector.down, shifts.1, place.row, down, place.rows),
        limit(vector.across, shifts.0, place.column, across, place.columns),
    )
}

/// Predicts from a picture of the same size.
fn plain<S: Sample>(
    out: &mut Window<'_, S>,
    area: Area,
    from: From<'_, S>,
    look: Look,
    room: &mut Room<S>,
) {
    let Room { edge, middle } = room;
    // whole lanes are read
    let width = area.width.next_multiple_of(8);
    let (left, right) = if look.across > 0 {
        (BEFORE, AFTER)
    } else {
        (0, 0)
    };
    let (above, below) = if look.down > 0 {
        (BEFORE, AFTER)
    } else {
        (0, 0)
    };
    let (x, y) = (look.x - left as i32, look.y - above as i32);
    let (across, rows) = (width + left + right, area.height + above + below);
    let inside = x >= 0
        && y >= 0
        && x + across as i32 - 1 <= from.last.0
        && y + rows as i32 - 1 <= from.last.1;
    let (samples, stride) = if inside {
        (
            &from.samples[y as usize * from.stride + x as usize..],
            from.stride,
        )
    } else {
        copy_edge(from, (x, y), (across, rows), edge);
        (&edge[..], STRIDE)
    };
    let taps = &TAPS[usize::from(look.filter)];
    let (taps_across, taps_down) = (taps[look.across], taps[look.down]);
    let lines = samples.chunks(stride).map(|line| &line[..across]);
    match (look.across > 0, look.down > 0) {
        (false, false) => {
            for (out, line) in out_rows(out, area).zip(lines) {
                copy(line, look, out);
            }
        }
        (true, false) => {
            for (out, line) in out_rows(out, area).zip(lines) {
                filter_across(line, taps_across, look, out);
            }
        }
        (false, true) => filter_down((samples, stride), taps_down, look, area, out),
        (true, true) => {
            let once = Look {
                second: false,
                ..look
            };
            for (line, out) in lines.zip(middle.chunks_mut(STRIDE)).take(rows) {
                filter_across(line, taps_across, once, &mut out[..width]);
            }
            filter_down((middle, STRIDE), taps_down, look, area, out);
        }
    }
}

/// The rows of an area.
fn out_rows<'a, S>(out: &'a mut Window<'_, S>, area: Area) -> impl Iterator<Item = &'a mut [S]> {
    let rows = out.below_mut(area.x, area.y).take(area.height);
    rows.map(move |row| &mut row[..area.width])
}

fn copy<S: Sample>(line: &[S], look: Look, out: &mut [S]) {
    let line = &line[..out.len()];
    if !look.second {
        out.copy_from_slice(line);
        return;
    }
    for (out, &sample) in out.iter_mut().zip(line) {
        *out = S::of((out.value() + sample.value() + 1) >> 1);
    }
}

/// Copies a part that is not all in the picture, with the samples at its edges beyond them.
fn copy_edge<S: Sample>(
    from: From<'_, S>,
    (x, y): (i32, i32),
    (width, height): (usize, usize),
    out: &mut [S],
) {
    let (last_x, last_y) = from.last;
    // how many are before the picture, and in it
    let before = (-x).clamp(0, width as i32) as usize;
    let inside = (last_x + 1 - x.max(0)).clamp(0, (width - before) as i32) as usize;
    for (row, out) in out.chunks_mut(STRIDE).take(height).enumerate() {
        let y = (y + row as i32).clamp(0, last_y) as usize;
        let line = &from.samples[y * from.stride..][..last_x as usize + 1];
        out[..before].fill(line[0]);
        if inside > 0 {
            let first = x.max(0) as usize;
            out[before..before + inside].copy_from_slice(&line[first..first + inside]);
        }
        out[before + inside..width].fill(line[last_x as usize]);
    }
}

/// Stores a lane, or its mean with what is there.
#[inline(always)]
fn put<S: Sample>(lane: Short, second: bool, out: &mut [S]) {
    by_eight(out, |out| {
        let lane = if second {
            lane.plus(S::load(out)).plus(Short::all(1)).part::<1>()
        } else {
            lane
        };
        S::store(lane, out);
    });
}

#[inline(always)]
fn eight<S: Sample>(samples: &[S], at: usize) -> Short {
    samples[at..].first_chunk().map_or(Short::all(0), S::load)
}

/// Filters between the samples of a row. `line` starts [`BEFORE`] the first one.
#[inline(always)]
fn filter_across<S: Sample>(line: &[S], taps: [i16; 8], look: Look, out: &mut [S]) {
    for (at, out) in out.chunks_mut(8).enumerate() {
        let line = &line[8 * at..][..15];
        let lanes = [0, 1, 2, 3, 4, 5, 6, 7].map(|by| eight(line, by));
        put(S::weigh(lanes, taps, look.depth), look.second, out);
    }
}

/// Filters between rows, the first of them [`BEFORE`] that of the area.
#[inline(always)]
fn filter_down<S: Sample>(
    (samples, stride): (&[S], usize),
    taps: [i16; 8],
    look: Look,
    area: Area,
    out: &mut Window<'_, S>,
) {
    for x in (0..area.width).step_by(8) {
        let mut rows = samples[x..].chunks(stride).map(|row| eight(row, 0));
        let mut next = || rows.next().unwrap_or(Short::all(0));
        let mut lanes = [(); 8].map(|()| Short::all(0));
        for lane in &mut lanes[1..] {
            *lane = next();
        }
        let rows = out.below_mut(area.x + x, area.y).take(area.height);
        for row in rows {
            let [_, a, b, c, d, e, f, g] = lanes;
            lanes = [a, b, c, d, e, f, g, next()];
            let end = (area.width - x).min(8);
            put(
                S::weigh(lanes, taps, look.depth),
                look.second,
                &mut row[..end],
            );
        }
    }
}

/// Predicts from a picture of another size, a sample after the other. `steps` are 16ths.
fn scaled<S: Sample>(
    out: &mut Window<'_, S>,
    area: Area,
    from: From<'_, S>,
    look: Look,
    (step_x, step_y): (usize, usize),
    room: &mut Room<S>,
) {
    let taps = &TAPS[usize::from(look.filter)];
    let most = i32::from(S::most(look.depth));
    let rows = ((area.height - 1) * step_y + look.down) / 16 + 8;
    let sum = |by: &[i16; 8], of: &dyn Fn(usize) -> S| {
        let parts = by.iter().enumerate();
        let sum: i32 = parts.map(|(at, &by)| i32::from(by) * of(at).value()).sum();
        S::of(((sum + 64) >> 7).clamp(0, most))
    };
    let middle = &mut room.middle;
    for (row, out) in middle.chunks_mut(STRIDE).take(rows).enumerate() {
        let y = (look.y + row as i32 - BEFORE as i32).clamp(0, from.last.1) as usize;
        let line = &from.samples[y * from.stride..][..from.last.0 as usize + 1];
        for (at, out) in out[..area.width].iter_mut().enumerate() {
            let place = look.across + at * step_x;
            let first = look.x + (place / 16) as i32 - BEFORE as i32;
            *out = sum(&taps[place % 16], &|at| {
                line[(first + at as i32).clamp(0, from.last.0) as usize]
            });
        }
    }
    let rows = out.below_mut(area.x, area.y).take(area.height);
    for (row, out) in rows.enumerate() {
        let place = look.down + row * step_y;
        let first = place / 16 * STRIDE;
        for (at, out) in out[..area.width].iter_mut().enumerate() {
            let sample = sum(&taps[place % 16], &|tap| middle[first + tap * STRIDE + at]);
            *out = if look.second {
                S::of((out.value() + sample.value() + 1) >> 1)
            } else {
                sample
            };
        }
    }
}
