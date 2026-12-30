//! Sixteen lines of bytes at once, for all but the strongest edges.

use super::{Limits, Line};
use crate::common::edge::{Bytes, Near};

/// How some lines are smoothed.
#[derive(Clone, Copy)]
struct Sixteen {
    alpha: Bytes,
    beta: Bytes,
    /// How far samples may move.
    most: Bytes,
    /// Lines that stay as they are.
    same: Bytes,
    is_soft: bool,
}

/// Smooths the 8 or 16 lines of an edge. `most` tells how far samples of each part may move, below 0
/// not at all.
#[inline]
pub(super) fn filter(samples: &mut [u8], line: Line, lines: usize, most: [i16; 4], limits: Limits) {
    /// For lines that stay, more than any sample may move.
    const NONE: u8 = u8::MAX;
    let all = |value: i32| Bytes::pair(value as u8, value as u8);
    let most = Bytes::repeated(most.map(|most| most as u8), lines == 2);
    let same = most.above(Bytes::pair(NONE - 1, NONE - 1));
    let how = Sixteen {
        alpha: all(limits.alpha - 1),
        beta: all(limits.beta - 1),
        most,
        // so do those that are not there
        same: same.or(Bytes::pair(0, if lines == 2 { NONE } else { 0 })),
        is_soft: limits.is_soft,
    };
    if line.along > 1 {
        columns(samples, line, 4 * lines, how);
    } else if lines == 4 {
        rows::<16>(samples, line, how);
    } else {
        rows::<8>(samples, line, how);
    }
}

/// `N` lines from one row to the next.
#[inline(always)]
fn rows<const N: usize>(samples: &mut [u8], line: Line, how: Sixteen) {
    let reach = if how.is_soft { 2 } else { 3 };
    let window = &mut samples[line.at - reach * line.across..];
    let window = &mut window[..(2 * reach - 1) * line.across + N];
    let mut around = [Bytes::zero(); 6];
    for at in 0..2 * reach {
        around[3 - reach + at] = load::<N>(&window[at * line.across..]);
    }
    let Some(moved) = how.smoothed(around) else {
        return;
    };
    for (at, lane) in moved.into_iter().enumerate() {
        store::<N>(lane, &mut window[(reach - 2 + at) * line.across..]);
    }
}

/// 16 samples, or 8.
#[inline(always)]
fn load<const N: usize>(row: &[u8]) -> Bytes {
    if N == 16 {
        row.first_chunk().map_or(Bytes::zero(), Bytes::load)
    } else {
        row.first_chunk().map_or(Bytes::zero(), Bytes::low)
    }
}

#[inline(always)]
fn store<const N: usize>(lane: Bytes, row: &mut [u8]) {
    if N == 16 {
        if let Some(row) = row.first_chunk_mut() {
            lane.store(row);
        }
    } else if let Some(row) = row.first_chunk_mut() {
        *row = lane.two()[0];
    }
}

/// Lines that are rows.
#[inline(always)]
fn columns(samples: &mut [u8], line: Line, lines: usize, how: Sixteen) {
    let window = &mut samples[line.at - 4..][..(lines - 1) * line.along + 8];
    let lanes = Bytes::columns_8(|row| {
        let row = window.get(row * line.along..);
        row.and_then(<[u8]>::first_chunk)
            .copied()
            .unwrap_or_default()
    });
    let [_, p2, p1, p0, q0, q1, q2, _] = lanes;
    let Some(moved) = how.smoothed([p2, p1, p0, q0, q1, q2]) else {
        return;
    };
    let rows = Bytes::rows_4(moved);
    for at in 0..lines {
        window[at * line.along..][2..6].copy_from_slice(&rows[at / 4][at % 4]);
    }
}

impl Sixteen {
    /// The two samples before the edge and those after it, smoothed. `None` when none change.
    #[inline(always)]
    fn smoothed(self, [p2, p1, p0, q0, q1, q2]: [Bytes; 6]) -> Option<[Bytes; 4]> {
        let Self { most, beta, .. } = self;
        let same = p0.apart(q0).above(self.alpha).or(self.same);
        let same = same.or(p1.apart(p0).above(beta));
        let same = same.or(q1.apart(q0).above(beta));
        if same.every() {
            return None;
        }
        let one = Bytes::pair(1, 1);
        let keep = |new: Bytes, old: Bytes| same.pick(old, new);
        if self.is_soft {
            let [p, q] = nearer([p1, p0, q0, q1], most.plus(one));
            return Some([p1, keep(p, p0), keep(q, q0), q1]);
        }
        let steep = [p2.apart(p0).above(beta), q2.apart(q0).above(beta)];
        let far = steep
            .iter()
            .fold(most, |far, steep| far.plus(steep.pick(Bytes::zero(), one)));
        let [p, q] = nearer([p1, p0, q0, q1], far);
        let middle = p0.mean(q0);
        let moved = |far: Bytes, own: Bytes, steep: Bytes| {
            // rounded down
            let half = far.mean(middle).less(far.odd(middle));
            let half = half.most(own.less(most)).least(own.plus(most));
            steep.pick(own, half)
        };
        Some([
            keep(moved(p2, p1, steep[0]), p1),
            keep(p, p0),
            keep(q, q0),
            keep(moved(q2, q1, steep[1]), q1),
        ])
    }
}

/// Both samples at an edge, moved to each other by up to `most`.
#[inline(always)]
fn nearer([p1, p0, q0, q1]: [Bytes; 4], most: Bytes) -> [Bytes; 2] {
    /// What is added to stay above 0 on the way.
    const MORE: u8 = 161;
    // an eighth of 4 (q0 - p0) + p1 - q1 + 4, rounded down, out of means that are rounded up
    let outer = p1.mean(q1.inverse()).mean(Bytes::pair(3, 3));
    let by = outer.mean(p0.odd(q0)).plus(q0.mean(p0.inverse()));
    let more = Bytes::pair(MORE, MORE);
    let (up, down) = (by.less(more).least(most), more.less(by).least(most));
    [p0.plus(up).less(down), q0.less(up).plus(down)]
}
