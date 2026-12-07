//! The loop filter (RFC 6386 section 15), applied to the whole frame after reconstruction, one
//! macroblock at a time in raster order. Filter edges are read and written through indices into
//! the plane, `step` being the distance across an edge and `along` the distance between pixels of
//! the edge.

use super::header::{Filter, Segmentation};
use super::modes::{B_PRED, MbInfo};
use super::recon::Planes;
use crate::webp::wrap::Low;

fn sat8(x: i32) -> i32 {
    x.clamp(-128, 127)
}

fn sat_u8(x: i32) -> u8 {
    x.clamp(0, 255).low_u8()
}

/// The sample `k` steps from the edge: `k < 0` on the p side, `k >= 0` on the q side.
fn at(buf: &[u8], q0: usize, step: usize, k: isize) -> i32 {
    i32::from(buf[q0.wrapping_add_signed(k * step.cast_signed())])
}

fn set(buf: &mut [u8], q0: usize, step: usize, k: isize, value: u8) {
    buf[q0.wrapping_add_signed(k * step.cast_signed())] = value;
}

fn simple_threshold(buf: &[u8], q0: usize, step: usize, limit: i32) -> bool {
    let p0 = at(buf, q0, step, -1);
    let q0v = at(buf, q0, step, 0);
    let p1 = at(buf, q0, step, -2);
    let q1 = at(buf, q0, step, 1);
    (p0 - q0v).abs() * 2 + ((p1 - q1).abs() >> 1) <= limit
}

fn normal_threshold(buf: &[u8], q0: usize, step: usize, edge: i32, interior: i32) -> bool {
    let p = |k: isize| at(buf, q0, step, -k - 1);
    let q = |k: isize| at(buf, q0, step, k);
    simple_threshold(buf, q0, step, 2 * edge + interior)
        && (p(3) - p(2)).abs() <= interior
        && (p(2) - p(1)).abs() <= interior
        && (p(1) - p(0)).abs() <= interior
        && (q(3) - q(2)).abs() <= interior
        && (q(2) - q(1)).abs() <= interior
        && (q(1) - q(0)).abs() <= interior
}

fn high_edge_variance(buf: &[u8], q0: usize, step: usize, threshold: i32) -> bool {
    (at(buf, q0, step, -2) - at(buf, q0, step, -1)).abs() > threshold
        || (at(buf, q0, step, 1) - at(buf, q0, step, 0)).abs() > threshold
}

/// The adjustment for an edge with inner samples only, or with outer taps too.
fn filter_common(buf: &mut [u8], q0: usize, step: usize, use_outer_taps: bool) {
    let p1 = at(buf, q0, step, -2);
    let p0 = at(buf, q0, step, -1);
    let q0v = at(buf, q0, step, 0);
    let q1 = at(buf, q0, step, 1);
    let mut a = 3 * (q0v - p0);
    if use_outer_taps {
        a += sat8(p1 - q1);
    }
    let a = sat8(a);
    let f1 = (if a + 4 > 127 { 127 } else { a + 4 }) >> 3;
    let f2 = (if a + 3 > 127 { 127 } else { a + 3 }) >> 3;
    set(buf, q0, step, -1, sat_u8(p0 + f2));
    set(buf, q0, step, 0, sat_u8(q0v - f1));
    if !use_outer_taps {
        let a = (f1 + 1) >> 1;
        set(buf, q0, step, -2, sat_u8(p1 + a));
        set(buf, q0, step, 1, sat_u8(q1 - a));
    }
}

/// The macroblock edge adjustment, which changes three samples on each side.
fn filter_mb_edge(buf: &mut [u8], q0: usize, step: usize) {
    let p2 = at(buf, q0, step, -3);
    let p1 = at(buf, q0, step, -2);
    let p0 = at(buf, q0, step, -1);
    let q0v = at(buf, q0, step, 0);
    let q1 = at(buf, q0, step, 1);
    let q2 = at(buf, q0, step, 2);
    let w = sat8(sat8(p1 - q1) + 3 * (q0v - p0));
    let a = (27 * w + 63) >> 7;
    set(buf, q0, step, -1, sat_u8(p0 + a));
    set(buf, q0, step, 0, sat_u8(q0v - a));
    let a = (18 * w + 63) >> 7;
    set(buf, q0, step, -2, sat_u8(p1 + a));
    set(buf, q0, step, 1, sat_u8(q1 - a));
    let a = (9 * w + 63) >> 7;
    set(buf, q0, step, -3, sat_u8(p2 + a));
    set(buf, q0, step, 2, sat_u8(q2 - a));
}

/// Filters `count` pixels along an edge, with the macroblock-edge rule or the subblock rule.
#[allow(clippy::too_many_arguments)] // the edge and the filter's strengths, as RFC 6386 passes them
fn normal_edge(
    buf: &mut [u8],
    q0: usize,
    step: usize,
    along: usize,
    count: usize,
    edge: i32,
    interior: i32,
    hev: i32,
    macroblock: bool,
) {
    for i in 0..count {
        let pos = q0 + i * along;
        if !normal_threshold(buf, pos, step, edge, interior) {
            continue;
        }
        if macroblock && !high_edge_variance(buf, pos, step, hev) {
            filter_mb_edge(buf, pos, step);
        } else {
            filter_common(
                buf,
                pos,
                step,
                macroblock || high_edge_variance(buf, pos, step, hev),
            );
        }
    }
}

fn simple_edge(buf: &mut [u8], q0: usize, step: usize, along: usize, limit: i32) {
    for i in 0..16 {
        let pos = q0 + i * along;
        if simple_threshold(buf, pos, step, limit) {
            filter_common(buf, pos, step, true);
        }
    }
}

/// The edge limit, the interior limit and the high-edge-variance threshold for a macroblock
/// (section 15.4). Key frames use the thresholds of the intra case.
fn parameters(filter: &Filter, segmentation: &Segmentation, info: &MbInfo) -> (i32, i32, i32) {
    let mut level = filter.level;
    if segmentation.enabled {
        let adjust = segmentation.filter_level[usize::from(info.segment)];
        level = if segmentation.absolute {
            adjust
        } else {
            level + adjust
        };
    }
    level = level.clamp(0, 63);
    if filter.deltas_enabled {
        level += filter.ref_delta[0];
        if info.y_mode == B_PRED {
            level += filter.mode_delta[0];
        }
        level = level.clamp(0, 63);
    }
    let mut interior = level;
    if filter.sharpness > 0 {
        interior >>= if filter.sharpness > 4 { 2 } else { 1 };
        interior = interior.min(9 - filter.sharpness);
    }
    let interior = interior.max(1);
    let mut hev = 0;
    if level >= 15 {
        hev += 1;
    }
    if level >= 40 {
        hev += 1;
    }
    (level, interior, hev)
}

/// Filters the whole frame in place. Does nothing when the frame's filter level is zero.
#[allow(clippy::cognitive_complexity)]
pub(crate) fn apply(
    planes: &mut Planes,
    mbs: &[MbInfo],
    mb_cols: usize,
    mb_rows: usize,
    filter: &Filter,
    segmentation: &Segmentation,
) {
    if filter.level == 0 {
        return;
    }
    let ys = planes.y_stride;
    let uvs = planes.uv_stride;
    for row in 0..mb_rows {
        for col in 0..mb_cols {
            let info = &mbs[row * mb_cols + col];
            let (edge, interior, hev) = parameters(filter, segmentation, info);
            if edge == 0 {
                continue;
            }
            let inner = info.has_coeffs || info.y_mode == B_PRED;
            let y0 = row * 16 * ys + col * 16;
            let uv0 = row * 8 * uvs + col * 8;
            if filter.simple {
                let mb_limit = (edge + 2) * 2 + interior;
                let b_limit = edge * 2 + interior;
                if col > 0 {
                    simple_edge(&mut planes.y, y0, 1, ys, mb_limit);
                }
                if inner {
                    for x in [4, 8, 12] {
                        simple_edge(&mut planes.y, y0 + x, 1, ys, b_limit);
                    }
                }
                if row > 0 {
                    simple_edge_h(&mut planes.y, y0, ys, mb_limit);
                }
                if inner {
                    for y in [4, 8, 12] {
                        simple_edge_h(&mut planes.y, y0 + y * ys, ys, b_limit);
                    }
                }
                continue;
            }
            if col > 0 {
                normal_edge(&mut planes.y, y0, 1, ys, 16, edge + 2, interior, hev, true);
                normal_edge(&mut planes.u, uv0, 1, uvs, 8, edge + 2, interior, hev, true);
                normal_edge(&mut planes.v, uv0, 1, uvs, 8, edge + 2, interior, hev, true);
            }
            if inner {
                for x in [4, 8, 12] {
                    normal_edge(&mut planes.y, y0 + x, 1, ys, 16, edge, interior, hev, false);
                }
                normal_edge(
                    &mut planes.u,
                    uv0 + 4,
                    1,
                    uvs,
                    8,
                    edge,
                    interior,
                    hev,
                    false,
                );
                normal_edge(
                    &mut planes.v,
                    uv0 + 4,
                    1,
                    uvs,
                    8,
                    edge,
                    interior,
                    hev,
                    false,
                );
            }
            if row > 0 {
                normal_edge(&mut planes.y, y0, ys, 1, 16, edge + 2, interior, hev, true);
                normal_edge(&mut planes.u, uv0, uvs, 1, 8, edge + 2, interior, hev, true);
                normal_edge(&mut planes.v, uv0, uvs, 1, 8, edge + 2, interior, hev, true);
            }
            if inner {
                for y in [4, 8, 12] {
                    normal_edge(
                        &mut planes.y,
                        y0 + y * ys,
                        ys,
                        1,
                        16,
                        edge,
                        interior,
                        hev,
                        false,
                    );
                }
                normal_edge(
                    &mut planes.u,
                    uv0 + 4 * uvs,
                    uvs,
                    1,
                    8,
                    edge,
                    interior,
                    hev,
                    false,
                );
                normal_edge(
                    &mut planes.v,
                    uv0 + 4 * uvs,
                    uvs,
                    1,
                    8,
                    edge,
                    interior,
                    hev,
                    false,
                );
            }
        }
    }
}

fn simple_edge_h(buf: &mut [u8], q0: usize, step: usize, limit: i32) {
    for i in 0..16 {
        let pos = q0 + i;
        if simple_threshold(buf, pos, step, limit) {
            filter_common(buf, pos, step, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::header::{Filter, Segmentation};
    use super::*;

    fn intra_mb(y_mode: u8) -> MbInfo {
        MbInfo {
            y_mode,
            ..MbInfo::default()
        }
    }

    #[test]
    fn thresholds_follow_the_level_and_sharpness() {
        let filter = Filter {
            level: 40,
            ..Filter::default()
        };
        assert_eq!(
            parameters(&filter, &Segmentation::default(), &intra_mb(0)),
            (40, 40, 2)
        );
        let sharp = Filter {
            level: 10,
            sharpness: 5,
            ..Filter::default()
        };
        assert_eq!(
            parameters(&sharp, &Segmentation::default(), &intra_mb(0)),
            (10, 2, 0)
        );
    }

    #[test]
    fn b_pred_adds_its_mode_delta_when_deltas_are_on() {
        let filter = Filter {
            level: 10,
            deltas_enabled: true,
            mode_delta: [5, 0, 0, 0],
            ..Filter::default()
        };
        assert_eq!(
            parameters(&filter, &Segmentation::default(), &intra_mb(B_PRED)).0,
            15
        );
        assert_eq!(
            parameters(&filter, &Segmentation::default(), &intra_mb(0)).0,
            10
        );
    }

    #[test]
    fn a_flat_edge_is_left_alone() {
        let mut buf = [40u8; 8];
        filter_common(&mut buf, 4, 1, true);
        assert_eq!(buf, [40u8; 8]);
    }
}
