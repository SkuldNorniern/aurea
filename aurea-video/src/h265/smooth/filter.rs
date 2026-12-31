//! What smoothing does to the samples across an edge.

use crate::common::lane::{Lane, Samples, Short};

/// How samples across an edge are changed.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) beta: i16,
    pub(super) moves: i16,
    /// Whether those before and after it stay as they are.
    pub(super) keeps: [bool; 2],
}

/// What is done to each of eight lines, all bits or none.
#[derive(Default)]
struct Masks {
    strong: [u16; 8],
    weak: [u16; 8],
    /// Whether the second samples from the edge change too.
    second: [[u16; 8]; 2],
    keeps: [[u16; 8]; 2],
    moves: [u16; 8],
}

/// Smooths four times two lines of chroma, given by their place across the edge.
#[inline(always)]
pub(super) fn chroma(lanes: &mut [Short; 8], limits: [Option<Limits>; 4], depth: u8) {
    let mut moves = [[0; 8]; 2];
    for (pair, limits) in limits.iter().enumerate() {
        let Some(limits) = limits else {
            continue;
        };
        for (moves, keeps) in moves.iter_mut().zip(limits.keeps) {
            if !keeps {
                moves[2 * pair..][..2].fill(limits.moves.cast_unsigned());
            }
        }
    }
    let [_, _, a, b, c, d, _, _] = *lanes;
    let none: Short = Lane::zero();
    let most = Short::all((1 << depth) - 1);
    let by = c.minus(b).times(4).plus(a.minus(d)).plus(Short::all(4));
    let by = by.right::<3>();
    let [before, after] = moves.map(|moves| {
        let moves = <Short as Samples>::load(&moves);
        by.within(none.minus(moves), moves)
    });
    lanes[3] = b.plus(before).within(none, most);
    lanes[4] = c.minus(after).within(none, most);
}

/// Smooths two times four lines of luma, given by their place across the edge. Gives whether any
/// changed.
#[inline(always)]
pub(super) fn luma(lanes: &mut [Short; 8], limits: [Option<Limits>; 2], depth: u8) -> bool {
    let [p3, p2, p1, p0, q0, q1, q2, q3] = *lanes;
    let bend = |a: Short, b: Short, c: Short| a.plus(c).apart(b.plus(b));
    let values = |lane: Short| {
        let mut out = [0; 8];
        Samples::store(lane, &mut out);
        out.map(i32::from)
    };
    let bends = [values(bend(p2, p1, p0)), values(bend(q2, q1, q0))];
    let flats = values(p3.apart(p0).plus(q0.apart(q3)));
    let steps = values(p0.apart(q0));
    let mut masks = Masks::default();
    let mut has_any = false;
    let mut has_strong = false;
    for (half, limits) in limits.into_iter().enumerate() {
        let Some(limits) = limits.filter(|limits| limits.moves > 0) else {
            continue;
        };
        let (beta, moves) = (i32::from(limits.beta), i32::from(limits.moves));
        let ends = [4 * half, 4 * half + 3];
        let [p, q] = [0, 1].map(|side| bends[side][ends[0]] + bends[side][ends[1]]);
        if p + q >= beta {
            continue;
        }
        let is_strong = ends.iter().all(|&at| {
            2 * (bends[0][at] + bends[1][at]) < beta >> 2
                && flats[at] < beta >> 3
                && steps[at] < (5 * moves + 1) >> 1
        });
        has_any = true;
        has_strong |= is_strong;
        let lines = 4 * half..4 * half + 4;
        let all = |is: bool| if is { u16::MAX } else { 0 };
        masks.strong[lines.clone()].fill(all(is_strong));
        masks.weak[lines.clone()].fill(all(!is_strong));
        for (side, bend) in [p, q].into_iter().enumerate() {
            let is_flat = bend < (beta + (beta >> 1)) >> 3;
            masks.second[side][lines.clone()].fill(all(is_flat));
            masks.keeps[side][lines.clone()].fill(all(limits.keeps[side]));
        }
        masks.moves[lines].fill(limits.moves.cast_unsigned());
    }
    if !has_any {
        return false;
    }
    let was = *lanes;
    let load = |values: &[u16; 8]| <Short as Samples>::load(values);
    weak(lanes, &masks, depth);
    if has_strong {
        let mask = load(&masks.strong);
        let done = strong(was, load(&masks.moves));
        for (lane, done) in lanes[1..7].iter_mut().zip(done) {
            *lane = mask.pick(done, *lane);
        }
    }
    for (side, mask) in masks.keeps.iter().enumerate() {
        if mask.contains(&u16::MAX) {
            let mask = load(mask);
            for at in 4 * side..4 * side + 4 {
                lanes[at] = mask.pick(was[at], lanes[at]);
            }
        }
    }
    true
}

/// The three samples on each side, as means of those around them.
#[inline(always)]
fn strong([p3, p2, p1, p0, q0, q1, q2, q3]: [Short; 8], moves: Short) -> [Short; 6] {
    let most = moves.plus(moves);
    let near = |value: Short, from: Short| value.within(from.minus(most), from.plus(most));
    let half = Short::all(4);
    let side = |[d, c, b, a, x, y]: [Short; 6]| {
        // the three at the edge
        let sum = b.plus(a).plus(x);
        let first = c.plus(sum).plus(sum).plus(y).plus(half).right::<3>();
        let second = c.plus(sum).plus(Short::all(2)).right::<2>();
        let both = d.plus(c);
        let third = both.plus(both).plus(c).plus(sum).plus(half).right::<3>();
        [near(third, c), near(second, b), near(first, a)]
    };
    let [a, b, c] = side([p3, p2, p1, p0, q0, q1]);
    let [f, e, d] = side([q3, q2, q1, q0, p0, p1]);
    [a, b, c, d, e, f]
}

/// Up to two samples on each side, by how far apart they are.
#[inline(always)]
fn weak(lanes: &mut [Short; 8], masks: &Masks, depth: u8) {
    let [_, p2, p1, p0, q0, q1, q2, _] = *lanes;
    let load = |values: &[u16; 8]| <Short as Samples>::load(values);
    let most = Short::all((1 << depth) - 1);
    let none: Short = Lane::zero();
    let moves = load(&masks.moves);
    // (9 * (q0 - p0) - 3 * (q1 - p1) + 8) >> 4, of which not all would fit
    let near = q0.minus(p0);
    let third = near.plus(near).plus(near).minus(q1.minus(p1));
    let whole = third.right::<4>();
    let rest = third.minus(whole.times(16));
    let by = whole
        .times(3)
        .plus(rest.times(3).plus(Short::all(8)).right::<4>());
    // none where it is too far
    let far = by.apart(none);
    let is_near = moves.times(10).above(far);
    let mask = is_near.pick(load(&masks.weak), none);
    let by = by.within(none.minus(moves), moves);
    let sample = |value: Short| value.within(none, most);
    lanes[3] = mask.pick(sample(p0.plus(by)), p0);
    lanes[4] = mask.pick(sample(q0.minus(by)), q0);
    let half = moves.right::<1>();
    let second = |outer: Short, own: Short, inner: Short, by: Short| {
        let mean = outer.plus(inner).plus(Short::all(1)).right::<1>();
        let by = mean.minus(own).plus(by).right::<1>();
        sample(own.plus(by.within(none.minus(half), half)))
    };
    let of = |side: usize| mask.pick(load(&masks.second[side]), none);
    lanes[2] = of(0).pick(second(p2, p1, p0, by), p1);
    lanes[5] = of(1).pick(second(q2, q1, q0, none.minus(by)), q1);
}
