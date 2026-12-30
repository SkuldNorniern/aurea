//! Smooths one line of samples at a time, where lines differ or have more bits than lanes can take.

use super::filter::{Limits, Line, MOST};
use crate::common::sample::Sample;

/// Smooths one line of samples across an edge (8.7.2.3 and 8.7.2.4).
#[inline(always)]
pub(super) fn smooth<S: Sample>(samples: &mut [S], line: Line, strength: u8, limits: Limits) {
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
