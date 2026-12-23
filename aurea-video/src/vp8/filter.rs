//! The loop filter (RFC 6386 section 15), run over the whole frame once it is reconstructed, one
//! macroblock at a time in raster order.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
// a place is one index into all eight lanes
#![allow(clippy::needless_range_loop)]

use super::header::Carried;
use super::modes::{B_PRED, MbInfo, Modes, Motion};
use crate::frame::Planes;

/// Samples across an edge, four on each side, for `N` places along it.
type Lanes<const N: usize> = [[i16; N]; 8];

/// Which way an edge runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// Samples left and right of it.
    Upright,
    /// Samples above and below it.
    Level,
}

impl Edge {
    #[inline(always)]
    fn gather<const N: usize>(self, block: &[u8], stride: usize) -> Lanes<N> {
        let mut lanes = [[0; N]; 8];
        if self == Self::Level {
            for (lane, line) in lanes.iter_mut().zip(block.chunks(stride)) {
                *lane = widen(line);
            }
            return lanes;
        }
        for (n, line) in block.chunks(stride).take(N).enumerate() {
            for (lane, sample) in lanes.iter_mut().zip(&line[..8]) {
                lane[n] = i16::from(*sample);
            }
        }
        lanes
    }

    #[inline(always)]
    fn scatter<const N: usize>(self, lanes: &Lanes<N>, block: &mut [u8], stride: usize) {
        if self == Self::Level {
            for (lane, line) in lanes.iter().zip(block.chunks_mut(stride)) {
                for (sample, value) in line.iter_mut().zip(lane) {
                    *sample = *value as u8;
                }
            }
            return;
        }
        for (n, line) in block.chunks_mut(stride).take(N).enumerate() {
            for (lane, sample) in lanes.iter().zip(&mut line[..8]) {
                *sample = lane[n] as u8;
            }
        }
    }
}

/// How strongly a macroblock's edges are filtered (section 15.4).
#[derive(Clone, Copy)]
struct Strength {
    /// The largest step across an edge of the macroblock, and across one inside it.
    outer: i16,
    inner: i16,
    /// The largest step between the samples on one side.
    interior: i16,
    /// The step beside the edge that counts as detail.
    detail: i16,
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
        outer: ((level + 2) * 2 + interior) as i16,
        inner: (level * 2 + interior) as i16,
        interior: interior as i16,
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
    let (stride, uv_stride) = (planes.y_stride, planes.uv_stride);
    strength.plane::<16>(&mut planes.y, stride, (col, row), edges);
    if !strength.simple {
        strength.plane::<8>(&mut planes.u, uv_stride, (col, row), edges);
        strength.plane::<8>(&mut planes.v, uv_stride, (col, row), edges);
    }
}

impl Strength {
    /// Filters one plane of a macroblock, `N` samples a side: the upright edges, then the level.
    fn plane<const N: usize>(
        self,
        plane: &mut [u8],
        stride: usize,
        (col, row): (usize, usize),
        edges: Edges,
    ) {
        let at = (row * stride + col) * N;
        let ways = [
            (Edge::Upright, edges.left, 4),
            (Edge::Level, edges.above, 4 * stride),
        ];
        for (edge, shared, step) in ways {
            // four samples before the edge
            if shared {
                self.filter::<N>(&mut plane[at - step..], stride, edge, true);
            }
            if edges.inside {
                for i in 0..N / 4 - 1 {
                    self.filter::<N>(&mut plane[at + i * step..], stride, edge, false);
                }
            }
        }
    }

    /// Filters `N` places along the edge four samples into `block`: a macroblock's own, or one
    /// inside it.
    fn filter<const N: usize>(self, block: &mut [u8], stride: usize, edge: Edge, outer: bool) {
        let mut lanes = edge.gather::<N>(block, stride);
        if self.simple {
            self.simple(&mut lanes, outer);
        } else if outer {
            self.outer(&mut lanes);
        } else {
            self.inner(&mut lanes);
        }
        edge.scatter(&lanes, block, stride);
    }

    #[inline(always)]
    fn step(p1: i16, p0: i16, q0: i16, q1: i16) -> i16 {
        (p0 - q0).abs() * 2 + ((p1 - q1).abs() >> 1)
    }

    /// Whether place `n` is smooth enough on both sides to be filtered.
    #[inline(always)]
    fn smooth<const N: usize>(self, lanes: &Lanes<N>, n: usize, limit: i16) -> bool {
        // written out: a closure over the lanes is not always inlined, and then none of this is
        // done for many places at once
        let [p3, p2, p1, p0, q0, q1, q2, q3] = lanes;
        let (p3, p2, p1, p0) = (p3[n], p2[n], p1[n], p0[n]);
        let (q0, q1, q2, q3) = (q0[n], q1[n], q2[n], q3[n]);
        let most = (p3 - p2)
            .abs()
            .max((p2 - p1).abs())
            .max((p1 - p0).abs())
            .max((q3 - q2).abs())
            .max((q2 - q1).abs())
            .max((q1 - q0).abs());
        (most <= self.interior) & (Self::step(p1, p0, q0, q1) <= limit)
    }

    #[inline(always)]
    fn detailed<const N: usize>(self, lanes: &Lanes<N>, n: usize) -> bool {
        let (p, q) = (lanes[2][n] - lanes[3][n], lanes[5][n] - lanes[4][n]);
        p.abs().max(q.abs()) > self.detail
    }

    fn simple<const N: usize>(self, lanes: &mut Lanes<N>, outer: bool) {
        let limit = if outer { self.outer } else { self.inner };
        for n in 0..N {
            let (p1, p0, q0, q1) = (lanes[2][n], lanes[3][n], lanes[4][n], lanes[5][n]);
            let on = Self::step(p1, p0, q0, q1) <= limit;
            let by = only(on, sat8(sat8(p1 - q1) + 3 * (q0 - p0)));
            let (up, down) = halves(by);
            lanes[3][n] = sat_u8(p0 + up);
            lanes[4][n] = sat_u8(q0 - down);
        }
    }

    /// The edge of a macroblock, which changes three samples on each side.
    fn outer<const N: usize>(self, lanes: &mut Lanes<N>) {
        for n in 0..N {
            let on = self.smooth(lanes, n, self.outer);
            let detailed = self.detailed(lanes, n);
            let (p2, p1, p0) = (lanes[1][n], lanes[2][n], lanes[3][n]);
            let (q0, q1, q2) = (lanes[4][n], lanes[5][n], lanes[6][n]);
            let by = only(on, sat8(sat8(p1 - q1) + 3 * (q0 - p0)));
            let (up, down) = halves(only(detailed, by));
            let wide = only(!detailed, by);
            let near = (27 * wide + 63) >> 7;
            let mid = (18 * wide + 63) >> 7;
            let far = (9 * wide + 63) >> 7;
            lanes[1][n] = sat_u8(p2 + far);
            lanes[2][n] = sat_u8(p1 + mid);
            lanes[3][n] = sat_u8(p0 + near + up);
            lanes[4][n] = sat_u8(q0 - near - down);
            lanes[5][n] = sat_u8(q1 - mid);
            lanes[6][n] = sat_u8(q2 - far);
        }
    }

    /// An edge inside a macroblock.
    fn inner<const N: usize>(self, lanes: &mut Lanes<N>) {
        for n in 0..N {
            let on = self.smooth(lanes, n, self.inner);
            let detailed = self.detailed(lanes, n);
            let (p1, p0, q0, q1) = (lanes[2][n], lanes[3][n], lanes[4][n], lanes[5][n]);
            let by = only(on, sat8(only(detailed, sat8(p1 - q1)) + 3 * (q0 - p0)));
            let (up, down) = halves(by);
            let beside = only(on & !detailed, (down + 1) >> 1);
            lanes[2][n] = sat_u8(p1 + beside);
            lanes[3][n] = sat_u8(p0 + up);
            lanes[4][n] = sat_u8(q0 - down);
            lanes[5][n] = sat_u8(q1 - beside);
        }
    }
}

fn widen<const N: usize>(line: &[u8]) -> [i16; N] {
    let mut out = [0; N];
    for (value, sample) in out.iter_mut().zip(line) {
        *value = i16::from(*sample);
    }
    out
}

/// What the sample before an edge gains and the one after it loses.
#[inline(always)]
fn halves(by: i16) -> (i16, i16) {
    ((by + 3).min(127) >> 3, (by + 4).min(127) >> 3)
}

#[inline(always)]
fn only(on: bool, value: i16) -> i16 {
    if on { value } else { 0 }
}

#[inline(always)]
fn sat8(value: i16) -> i16 {
    value.clamp(-128, 127)
}

#[inline(always)]
fn sat_u8(value: i16) -> i16 {
    value.clamp(0, 255)
}
