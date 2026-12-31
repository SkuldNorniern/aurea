//! The loop filter (RFC 6386 section 15), run over the whole frame once it is reconstructed, one
//! macroblock at a time in raster order.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use alloc::vec::Vec;
use core::array;

use super::header::Carried;
use super::modes::{B_PRED, MbInfo, Modes, Motion};
use crate::common::edge::{Bytes, Limits, Near, is_kept, narrow};
use crate::common::lane::{Samples, Short};
use crate::frame::Planes;

/// How strongly a macroblock's edges are filtered (section 15.4).
#[derive(Clone, Copy)]
struct Strength {
    /// The largest step across an edge of the macroblock, and across one inside it.
    outer: u8,
    inner: u8,
    /// The largest step between the samples on one side.
    interior: u8,
    /// The step beside the edge that counts as detail.
    detail: u8,
    simple: bool,
}

fn level(carried: &Carried, info: &MbInfo) -> i32 {
    let filter = &carried.filter;
    let level = carried
        .segmentation
        .filter_level(usize::from(info.segment), filter.level)
        .clamp(0, 63);
    if !filter.deltas_enabled {
        return level;
    }
    let by_mode = match info.motion {
        Motion::Intra if info.y_mode == B_PRED => filter.mode_delta[0],
        Motion::Intra => 0,
        Motion::Zero => filter.mode_delta[1],
        Motion::Whole => filter.mode_delta[2],
        Motion::Split => filter.mode_delta[3],
    };
    (level + filter.ref_delta[usize::from(info.reference)] + by_mode).clamp(0, 63)
}

/// `None` for a macroblock that is left alone.
fn strength(carried: &Carried, info: &MbInfo, key: bool) -> Option<Strength> {
    let level = level(carried, info);
    if level == 0 {
        return None;
    }
    let sharpness = carried.filter.sharpness;
    let mut interior = level;
    if sharpness > 0 {
        interior >>= if sharpness > 4 { 2 } else { 1 };
        interior = interior.min(9 - sharpness);
    }
    let interior = interior.max(1);
    let detail = match (key, level) {
        (true, 40..) => 2,
        (true, 15..) => 1,
        (false, 40..) => 3,
        (false, 20..) => 2,
        (false, 15..) => 1,
        _ => 0,
    };
    Some(Strength {
        outer: ((level + 2) * 2 + interior) as u8,
        inner: (level * 2 + interior) as u8,
        interior: interior as u8,
        detail,
        simple: carried.filter.simple,
    })
}

/// Filters the whole frame in place.
pub(super) fn apply(planes: &mut Planes, modes: &Modes, carried: &Carried, key: bool) {
    if carried.filter.level == 0 {
        return;
    }
    for row in 0..modes.rows {
        for (col, info) in modes.row(row).iter().enumerate() {
            let Some(strength) = strength(carried, info, key) else {
                continue;
            };
            let inside = info.has_coeffs || !info.has_y2();
            macroblock(planes, (col, row), strength, inside);
        }
    }
}

/// The edges of a macroblock to filter: the two it shares, and those between its blocks.
#[derive(Clone, Copy)]
struct Edges {
    left: bool,
    above: bool,
    inside: bool,
}

fn macroblock(planes: &mut Planes, (col, row): (usize, usize), strength: Strength, inside: bool) {
    let edges = Edges {
        left: col > 0,
        above: row > 0,
        inside,
    };
    let at = (row * planes.y_stride + col) * 16;
    strength.luma(&mut planes.y, planes.y_stride, at, edges);
    if !strength.simple {
        let at = (row * planes.uv_stride + col) * 8;
        let both = [&mut planes.u, &mut planes.v].map(Vec::as_mut_slice);
        strength.chroma(both, planes.uv_stride, at, edges);
    }
}

/// Samples across an edge, four on each side, for 16 places along it.
type Lanes = [Bytes; 8];

impl Strength {
    fn luma(self, plane: &mut [u8], stride: usize, at: usize, edges: Edges) {
        // four samples before the edge
        let mut upright = |from: usize, outer: bool| {
            let block = &mut plane[from..];
            let mut lanes = Bytes::columns_8(|row| part(&block[row * stride..]));
            self.filter(&mut lanes, outer);
            for (pair, two) in Bytes::rows_8(lanes).into_iter().enumerate() {
                for (row, samples) in two.two().iter().enumerate() {
                    block[(2 * pair + row) * stride..][..8].copy_from_slice(samples);
                }
            }
        };
        if edges.left {
            upright(at - 4, true);
        }
        if edges.inside {
            (0..3).for_each(|edge| upright(at + 4 * edge, false));
        }
        let mut level = |from: usize, outer: bool| {
            let block = &mut plane[from..];
            let mut lanes = array::from_fn(|row| Bytes::load(&part(&block[row * stride..])));
            self.filter(&mut lanes, outer);
            for (lane, row) in lanes.into_iter().zip(block.chunks_mut(stride)) {
                if let Some(row) = row.first_chunk_mut() {
                    lane.store(row);
                }
            }
        };
        if edges.above {
            level(at - 4 * stride, true);
        }
        if edges.inside {
            (0..3).for_each(|edge| level(at + 4 * edge * stride, false));
        }
    }

    /// Both planes at once, each with half of the places.
    fn chroma(self, planes: [&mut [u8]; 2], stride: usize, at: usize, edges: Edges) {
        let [u, v] = planes;
        let mut upright = |from: usize, outer: bool| {
            let (u, v) = (&mut u[from..], &mut v[from..]);
            let mut lanes = Bytes::columns_8(|row| match row {
                0..8 => part(&u[row * stride..]),
                _ => part(&v[(row - 8) * stride..]),
            });
            self.filter(&mut lanes, outer);
            for (pair, two) in Bytes::rows_8(lanes).into_iter().enumerate() {
                let plane = if pair < 4 { &mut *u } else { &mut *v };
                for (row, samples) in two.two().iter().enumerate() {
                    plane[(2 * (pair % 4) + row) * stride..][..8].copy_from_slice(samples);
                }
            }
        };
        if edges.left {
            upright(at - 4, true);
        }
        if edges.inside {
            upright(at, false);
        }
        let mut level = |from: usize, outer: bool| {
            let (u, v) = (&mut u[from..], &mut v[from..]);
            let mut lanes = array::from_fn(|row| {
                let half =
                    |plane: &[u8]| u128::from(u64::from_le_bytes(part(&plane[row * stride..])));
                Bytes::load(&(half(u) | half(v) << 64).to_le_bytes())
            });
            self.filter(&mut lanes, outer);
            for (row, lane) in lanes.into_iter().enumerate() {
                let [first, last] = lane.two();
                u[row * stride..][..8].copy_from_slice(&first);
                v[row * stride..][..8].copy_from_slice(&last);
            }
        };
        if edges.above {
            level(at - 4 * stride, true);
        }
        if edges.inside {
            level(at, false);
        }
    }

    /// Filters the places along the edge in the middle of `lanes`: a macroblock's own, or one
    /// inside it.
    #[inline(always)]
    fn filter(self, lanes: &mut Lanes, outer: bool) {
        let edge = if outer { self.outer } else { self.inner };
        let limits = [self.interior, edge, self.detail].map(u16::from);
        let limits = Limits::<Bytes>::of(limits, limits);
        // the simple filter looks at the edge only
        let sides = if self.simple { 1 } else { 4 };
        let kept = is_kept(lanes, sides, &limits);
        if kept.every() {
            return;
        }
        let mut done = *lanes;
        if self.simple {
            closer(&mut done);
        } else if outer {
            self.shared(&mut done);
        } else {
            narrow(&mut done, &limits);
        }
        for (lane, done) in lanes.iter_mut().zip(done) {
            *lane = kept.pick(*lane, done);
        }
    }

    /// The edge of a macroblock, where three samples on each side change unless there is detail.
    #[inline(always)]
    fn shared(self, lanes: &mut Lanes) {
        let detail = Bytes::pair(self.detail, self.detail);
        let [_, _, b, a, x, y, ..] = *lanes;
        let detailed = b.apart(a).above(detail).or(y.apart(x).above(detail));
        let mut close = *lanes;
        closer(&mut close);
        if !detailed.every() {
            let mut halves = [[Short::all(0); 8]; 2];
            for (at, lane) in lanes.iter().enumerate() {
                [halves[0][at], halves[1][at]] = lane.halves();
            }
            let [low, high] = [moved(&halves[0]), moved(&halves[1])];
            for (at, lane) in close.iter_mut().enumerate() {
                *lane = detailed.pick(*lane, Bytes::of_halves([low[at], high[at]]));
            }
        }
        *lanes = close;
    }
}

/// The samples with three on each side of the edge moved, the farther the less.
#[inline(always)]
fn moved(lanes: &[Short; 8]) -> [Short; 8] {
    let [p3, p2, p1, p0, q0, q1, q2, q3] = *lanes;
    let clip = |value: Short| value.within(Short::all(-128), Short::all(127));
    let step = q0.minus(p0);
    let by = clip(clip(p1.minus(q1)).plus(step).plus(step).plus(step));
    let part = |of: i16| by.times(of).plus(Short::all(63)).right::<7>();
    let (near, mid, far) = (part(27), part(18), part(9));
    [
        p3,
        p2.plus(far),
        p1.plus(mid),
        p0.plus(near),
        q0.minus(near),
        q1.minus(mid),
        q2.minus(far),
        q3,
    ]
}

/// Moves the two samples beside the edge together, by those beside them too.
#[inline(always)]
fn closer(lanes: &mut Lanes) {
    let [_, _, b, a, x, y, ..] = *lanes;
    let everywhere = Bytes::pair(255, 255);
    let [_, a, x, _] = Bytes::closer([b, a, x, y], everywhere, 8);
    [lanes[3], lanes[4]] = [a, x];
}

/// The samples `from` starts with.
#[inline(always)]
fn part<const N: usize>(from: &[u8]) -> [u8; N] {
    from.first_chunk().copied().unwrap_or([0; N])
}
