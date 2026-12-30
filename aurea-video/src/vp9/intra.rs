//! Prediction from the samples around a block (8.5.1 of the specification).

use super::sample::Sample;
use crate::common::window::Window;

/// What is predicted.
#[derive(Clone, Copy)]
pub(super) struct Target {
    pub(super) x: usize,
    pub(super) y: usize,
    /// Samples on each side, 4 to 32.
    pub(super) side: usize,
    pub(super) has_above: bool,
    pub(super) has_left: bool,
    /// Whether the samples above go on to the right of the block.
    pub(super) goes_on: bool,
    /// Samples of the plane that belong to a cell, across and down.
    pub(super) size: (usize, usize),
    pub(super) depth: u8,
}

/// The samples around a block, with the one in the corner in between.
struct Around<S> {
    /// From the corner on.
    above: [S; 65],
    left: [S; 32],
}

impl<S: Sample> Around<S> {
    fn new(plane: &Window<'_, S>, target: Target) -> Self {
        let Target { x, y, side, .. } = target;
        let half = 1 << (target.depth - 1);
        let mut around = Self {
            above: [S::of(half - 1); 65],
            left: [S::of(half + 1); 32],
        };
        if target.has_above {
            let wanted = if target.goes_on { 2 * side } else { side };
            let len = wanted.min(target.size.0 - x);
            let above = &mut around.above[1..];
            above[..len].copy_from_slice(plane.row(x, y - 1, len));
            let last = above[len - 1];
            above[len..2 * side].fill(last);
            around.above[0] = if target.has_left {
                *plane.at(x - 1, y - 1)
            } else {
                S::of(half + 1)
            };
        }
        if target.has_left {
            let len = side.min(target.size.1 - y);
            for (sample, row) in around.left.iter_mut().zip(plane.below(x - 1, y)).take(len) {
                *sample = row[0];
            }
            let last = around.left[len - 1];
            around.left[len..side].fill(last);
        }
        around
    }
}

/// The mean of two, or of three with the second twice, rounded.
fn two(a: i32, b: i32) -> i32 {
    (a + b + 1) >> 1
}

fn three(a: i32, b: i32, c: i32) -> i32 {
    (a + 2 * b + c + 2) >> 2
}

/// Predicts a square with the mode.
pub(super) fn predict<S: Sample>(plane: &mut Window<'_, S>, target: Target, mode: u8) {
    let around = Around::new(plane, target);
    let side = target.side;
    let above = &around.above[1..];
    let left = &around.left[..side];
    match mode {
        0 => {
            let value = mean(&around, target);
            for row in rows(plane, target) {
                row.fill(value);
            }
        }
        1 => {
            for row in rows(plane, target) {
                row.copy_from_slice(&above[..side]);
            }
        }
        2 => {
            for (row, &left) in rows(plane, target).zip(left) {
                row.fill(left);
            }
        }
        3 | 8 => to_the_left(plane, target, &above[..2 * side], mode == 3),
        7 => up(plane, target, left),
        9 => {
            let most = i32::from(S::most(target.depth));
            let corner = around.above[0].value();
            for (row, left) in rows(plane, target).zip(left) {
                let by = left.value() - corner;
                for (sample, above) in row.iter_mut().zip(above) {
                    *sample = S::of((above.value() + by).clamp(0, most));
                }
            }
        }
        4 => halfway(plane, target, &Line::new(&around, side)),
        5 => steep(plane, target, &Line::new(&around, side)),
        _ => shallow(plane, target, &Line::new(&around, side)),
    }
}

fn rows<'a, S: Sample>(
    plane: &'a mut Window<'_, S>,
    target: Target,
) -> impl Iterator<Item = &'a mut [S]> {
    let rows = plane.below_mut(target.x, target.y).take(target.side);
    rows.map(move |row| &mut row[..target.side])
}

fn mean<S: Sample>(around: &Around<S>, target: Target) -> S {
    let side = target.side;
    let sum = |samples: &[S]| samples.iter().map(|sample| sample.value()).sum::<i32>();
    let above = || sum(&around.above[1..=side]);
    let left = || sum(&around.left[..side]);
    let half = side as i32 / 2;
    let shift = side.trailing_zeros();
    S::of(match (target.has_above, target.has_left) {
        (true, true) => (above() + left() + 2 * half) >> (shift + 1),
        (true, false) => (above() + half) >> shift,
        (false, true) => (left() + half) >> shift,
        (false, false) => 1 << (target.depth - 1),
    })
}

/// From above on the right, by 45 degrees or 63.
fn to_the_left<S: Sample>(plane: &mut Window<'_, S>, target: Target, above: &[S], even: bool) {
    let side = target.side;
    let at = |at: usize| above[at.min(2 * side - 1)].value();
    let mut blend = [S::default(); 64];
    let mut between = [S::default(); 64];
    for from in 0..2 * side {
        blend[from] = S::of(three(at(from), at(from + 1), at(from + 2)));
        between[from] = S::of(two(at(from), at(from + 1)));
    }
    if even {
        // the last one is not blended
        blend[2 * side - 2] = above[2 * side - 1];
    }
    for (y, row) in rows(plane, target).enumerate() {
        if even {
            row.copy_from_slice(&blend[y..y + side]);
        } else {
            let from = if y % 2 == 0 { &between } else { &blend };
            row.copy_from_slice(&from[y / 2..y / 2 + side]);
        }
    }
}

/// From the left below, by 207 degrees.
fn up<S: Sample>(plane: &mut Window<'_, S>, target: Target, left: &[S]) {
    let side = target.side;
    let at = |at: usize| left[at.min(side - 1)].value();
    // two steps along each sample on the left, and the last one goes on
    let mut line = [left[side - 1]; 96];
    for from in 0..side - 1 {
        line[2 * from] = S::of(two(at(from), at(from + 1)));
        line[2 * from + 1] = S::of(three(at(from), at(from + 1), at(from + 2)));
    }
    for (y, row) in rows(plane, target).enumerate() {
        row.copy_from_slice(&line[2 * y..2 * y + side]);
    }
}

/// The samples to the left from the lowest one on, up over the corner, then those above.
struct Line {
    values: [i32; 65],
}

impl Line {
    fn new<S: Sample>(around: &Around<S>, side: usize) -> Self {
        let mut values = [0; 65];
        for (out, sample) in values[..side].iter_mut().rev().zip(&around.left) {
            *out = sample.value();
        }
        for (out, sample) in values[side..=2 * side].iter_mut().zip(&around.above) {
            *out = sample.value();
        }
        Self { values }
    }

    /// The mean around a sample.
    fn blend<S: Sample>(&self, at: usize) -> S {
        let line = &self.values;
        S::of(three(line[at - 1], line[at], line[at + 1]))
    }

    /// The mean of a sample and the next one.
    fn between<S: Sample>(&self, at: usize) -> S {
        S::of(two(self.values[at], self.values[at + 1]))
    }
}

/// From above on the left, by 135 degrees.
fn halfway<S: Sample>(plane: &mut Window<'_, S>, target: Target, line: &Line) {
    let side = target.side;
    let mut whole = [S::default(); 64];
    for (at, out) in whole[1..2 * side].iter_mut().enumerate() {
        *out = line.blend(at + 1);
    }
    for (y, row) in rows(plane, target).enumerate() {
        row.copy_from_slice(&whole[side - y..2 * side - y]);
    }
}

/// From above on the left, by 117 degrees.
fn steep<S: Sample>(plane: &mut Window<'_, S>, target: Target, line: &Line) {
    let side = target.side;
    let half = side / 2;
    // of even rows and of odd ones, both behind what comes in from the left
    let (mut even, mut odd) = ([S::default(); 48], [S::default(); 48]);
    for x in 0..side {
        even[half + x] = line.between(side + x);
        odd[half + x] = line.blend(side + x);
    }
    for at in 0..half - 1 {
        even[half - 1 - at] = line.blend(side - 1 - 2 * at);
        odd[half - 1 - at] = line.blend(side - 2 - 2 * at);
    }
    for (y, row) in rows(plane, target).enumerate() {
        let from = if y % 2 == 0 { &even } else { &odd };
        row.copy_from_slice(&from[half - y / 2..][..side]);
    }
}

/// From above on the left, by 153 degrees.
fn shallow<S: Sample>(plane: &mut Window<'_, S>, target: Target, line: &Line) {
    let side = target.side;
    // two for each sample on the left, then those above
    let mut whole = [S::default(); 96];
    for at in 0..side {
        whole[2 * at] = line.between(at);
        whole[2 * at + 1] = line.blend(at + 1);
    }
    for at in 0..side - 2 {
        whole[2 * side + at] = line.blend(side + 1 + at);
    }
    for (y, row) in rows(plane, target).enumerate() {
        row.copy_from_slice(&whole[2 * (side - 1 - y)..][..side]);
    }
}
