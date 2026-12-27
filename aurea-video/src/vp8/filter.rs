//! The loop filter (RFC 6386 section 15), run over the whole frame once it is reconstructed, one
//! macroblock at a time in raster order.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
// a place is one index into all eight lanes
#![allow(clippy::needless_range_loop)]

use super::header::Carried;
use super::modes::{B_PRED, MbInfo, Modes, Motion};
use crate::frame::Planes;

/// Samples across an edge, four on each side, for `N` places along it.
type Lanes<const N: usize> = [[u8; N]; 8];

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
                lane.copy_from_slice(&line[..N]);
            }
            return lanes;
        }
        let (rows, _) = lanes.as_flattened_mut().as_chunks_mut::<8>();
        for (row, line) in rows.iter_mut().zip(block.chunks(stride)) {
            row.copy_from_slice(&line[..8]);
        }
        // `N` rows of eight become eight rows of `N`
        turned(lanes, N.ilog2())
    }

    #[inline(always)]
    fn scatter<const N: usize>(self, lanes: Lanes<N>, block: &mut [u8], stride: usize) {
        if self == Self::Level {
            for (lane, line) in lanes.iter().zip(block.chunks_mut(stride)) {
                line[..N].copy_from_slice(lane);
            }
            return;
        }
        let lanes = turned(lanes, 3);
        let (rows, _) = lanes.as_flattened().as_chunks::<8>();
        for (row, line) in rows.iter().zip(block.chunks_mut(stride)) {
            line[..8].copy_from_slice(row);
        }
    }
}

/// The rows and columns swapped, for `1 << bits` rows. Each step interleaves the two halves, which
/// moves a sample from place `n` to `2 * n`, round the end.
#[inline(always)]
fn turned<const N: usize>(mut lanes: Lanes<N>, bits: u32) -> Lanes<N> {
    for _ in 0..bits {
        let mut next = [[0; N]; 8];
        let (first, second) = lanes.as_flattened().split_at(4 * N);
        let (pairs, _) = next.as_flattened_mut().as_chunks_mut::<2>();
        for (pair, (a, b)) in pairs.iter_mut().zip(first.iter().zip(second)) {
            *pair = [*a, *b];
        }
        lanes = next;
    }
    lanes
}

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
        edge.scatter(lanes, block, stride);
    }

    #[inline(always)]
    fn step(p1: u8, p0: u8, q0: u8, q1: u8) -> u8 {
        let near = p0.abs_diff(q0);
        // no limit is as high as 255
        near.saturating_add(near)
            .saturating_add(p1.abs_diff(q1) >> 1)
    }

    /// Whether place `n` is smooth enough on both sides to be filtered.
    #[inline(always)]
    fn smooth<const N: usize>(self, lanes: &Lanes<N>, n: usize, limit: u8) -> bool {
        // written out: a closure over the lanes is not always inlined, and then none of this is
        // done for many places at once
        let [p3, p2, p1, p0, q0, q1, q2, q3] = lanes;
        let (p3, p2, p1, p0) = (p3[n], p2[n], p1[n], p0[n]);
        let (q0, q1, q2, q3) = (q0[n], q1[n], q2[n], q3[n]);
        let most = (p3.abs_diff(p2))
            .max(p2.abs_diff(p1))
            .max(p1.abs_diff(p0))
            .max(q3.abs_diff(q2))
            .max(q2.abs_diff(q1))
            .max(q1.abs_diff(q0));
        (most <= self.interior) & (Self::step(p1, p0, q0, q1) <= limit)
    }

    #[inline(always)]
    fn detailed<const N: usize>(self, lanes: &Lanes<N>, n: usize) -> bool {
        let (p, q) = (
            lanes[2][n].abs_diff(lanes[3][n]),
            lanes[5][n].abs_diff(lanes[4][n]),
        );
        p.max(q) > self.detail
    }

    fn simple<const N: usize>(self, lanes: &mut Lanes<N>, outer: bool) {
        let limit = if outer { self.outer } else { self.inner };
        for n in 0..N {
            let on = Self::step(lanes[2][n], lanes[3][n], lanes[4][n], lanes[5][n]) <= limit;
            let [p1, p0, q0, q1] = [2, 3, 4, 5].map(|lane: usize| signed(lanes[lane][n]));
            let (up, down) = halves(only(on, across(p1.saturating_sub(q1), p0, q0)));
            lanes[3][n] = unsigned(p0.saturating_add(up));
            lanes[4][n] = unsigned(q0.saturating_sub(down));
        }
    }

    /// The edge of a macroblock, which changes three samples on each side.
    fn outer<const N: usize>(self, lanes: &mut Lanes<N>) {
        for n in 0..N {
            let on = self.smooth(lanes, n, self.outer);
            let detailed = self.detailed(lanes, n);
            let (p2, p1, p0) = (
                signed(lanes[1][n]),
                signed(lanes[2][n]),
                signed(lanes[3][n]),
            );
            let (q0, q1, q2) = (
                signed(lanes[4][n]),
                signed(lanes[5][n]),
                signed(lanes[6][n]),
            );
            let by = only(on, across(p1.saturating_sub(q1), p0, q0));
            // one of the two is zero
            let (up, down) = halves(only(detailed, by));
            let wide = i16::from(only(!detailed, by));
            let near = ((27 * wide + 63) >> 7) as i8;
            let mid = ((18 * wide + 63) >> 7) as i8;
            let far = ((9 * wide + 63) >> 7) as i8;
            lanes[1][n] = unsigned(p2.saturating_add(far));
            lanes[2][n] = unsigned(p1.saturating_add(mid));
            lanes[3][n] = unsigned(p0.saturating_add(near + up));
            lanes[4][n] = unsigned(q0.saturating_sub(near + down));
            lanes[5][n] = unsigned(q1.saturating_sub(mid));
            lanes[6][n] = unsigned(q2.saturating_sub(far));
        }
    }

    /// An edge inside a macroblock.
    fn inner<const N: usize>(self, lanes: &mut Lanes<N>) {
        for n in 0..N {
            let on = self.smooth(lanes, n, self.inner);
            let detailed = self.detailed(lanes, n);
            let (p1, p0) = (signed(lanes[2][n]), signed(lanes[3][n]));
            let (q0, q1) = (signed(lanes[4][n]), signed(lanes[5][n]));
            let beyond = only(detailed, p1.saturating_sub(q1));
            let (up, down) = halves(only(on, across(beyond, p0, q0)));
            let beside = only(on & !detailed, (down + 1) >> 1);
            lanes[2][n] = unsigned(p1.saturating_add(beside));
            lanes[3][n] = unsigned(p0.saturating_add(up));
            lanes[4][n] = unsigned(q0.saturating_sub(down));
            lanes[5][n] = unsigned(q1.saturating_sub(beside));
        }
    }
}

/// `beyond` and three times the step from `p0` to `q0`.
#[inline(always)]
fn across(beyond: i8, p0: i8, q0: i8) -> i8 {
    let step = q0.saturating_sub(p0);
    beyond
        .saturating_add(step)
        .saturating_add(step)
        .saturating_add(step)
}

/// What the sample before an edge gains and the one after it loses.
#[inline(always)]
fn halves(by: i8) -> (i8, i8) {
    (by.saturating_add(3) >> 3, by.saturating_add(4) >> 3)
}

#[inline(always)]
fn only(on: bool, value: i8) -> i8 {
    if on { value } else { 0 }
}

/// A sample with grey at zero.
#[inline(always)]
fn signed(sample: u8) -> i8 {
    (sample ^ 0x80).cast_signed()
}

#[inline(always)]
fn unsigned(value: i8) -> u8 {
    value.cast_unsigned() ^ 0x80
}
