//! How two predictions of a block are put together (7.11.3.11 to 7.11.3.15 of the specification).

use core::cmp::Ordering;

use super::super::mode::Mode;
use super::super::sizes::Block;
use super::sample::{LANE, SIDE, lines, lines_mut, load, store};
use crate::common::lane::{Lane, Samples, Short};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blend {
    Even,
    /// The nearer reference counts more.
    Distance,
    /// One on each side of a line. The first is on the `other` one.
    Wedge {
        index: u8,
        other: bool,
    },
    /// By how much they differ.
    Difference {
        other: bool,
    },
    /// With one from the samples around the block, more of it near them, or on a side of a line.
    Intra {
        mode: Mode,
        wedge: Option<u8>,
    },
}

/// The modes that are blended with, in the order the specification numbers them.
pub(super) const INTRA: [Mode; 4] = [Mode::Dc, Mode::Vertical, Mode::Horizontal, Mode::Smooth];

/// Whether blocks of a size may be parted by a line.
pub(super) const fn has_wedge(block: Block) -> bool {
    matches!(block.across, 1..=3) && matches!(block.down, 1..=3)
}

/// The direction of a line, the first digit how far it goes down for how far it goes right.
#[derive(Clone, Copy)]
enum Line {
    Across,
    Down,
    /// 27, 63, 117 and 153 degrees.
    Flat,
    Steep,
    SteepBack,
    FlatBack,
}

impl Line {
    /// How much of the prediction beyond the line a sample has, with the line through the middle of
    /// 64 by 64 samples.
    fn weight(self, x: usize, y: usize) -> u8 {
        const LAST: usize = 63;
        let steep = |x: usize, y: usize| {
            let at = (x + y.div_ceil(2)).saturating_sub(16).min(LAST);
            edge(
                at,
                if y.is_multiple_of(2) {
                    &STEEP[0]
                } else {
                    &STEEP[1]
                },
            )
        };
        match self {
            Self::Down => edge(x, &STRAIGHT),
            Self::Across => edge(y, &STRAIGHT),
            Self::Steep => steep(x, y),
            Self::Flat => steep(y, x),
            Self::SteepBack => 64 - steep(LAST - x, y),
            Self::FlatBack => 64 - steep(LAST - y, x),
        }
    }
}

/// A line of weights, 0 before and 64 after those near the middle.
fn edge(at: usize, near: &[u8; 8]) -> u8 {
    const FIRST: usize = 28;
    match at.checked_sub(FIRST) {
        None => 0,
        Some(at) => near.get(at).copied().unwrap_or(64),
    }
}

const STRAIGHT: [u8; 8] = [0, 2, 7, 21, 43, 57, 62, 64];
/// Of even rows, then odd ones.
const STEEP: [[u8; 8]; 2] = [
    [1, 4, 11, 27, 46, 58, 62, 63],
    [1, 2, 6, 18, 37, 53, 60, 63],
];

/// The line of a wedge, and where it goes through the block, in eighths.
fn line(block: Block, index: u8) -> (Line, [usize; 2]) {
    use Line::{Across, Down, Flat, FlatBack, Steep, SteepBack};
    let straight = match block.across.cmp(&block.down) {
        Ordering::Less => [
            (Across, [4, 2]),
            (Across, [4, 4]),
            (Across, [4, 6]),
            (Down, [4, 4]),
        ],
        Ordering::Greater => [
            (Down, [2, 4]),
            (Down, [4, 4]),
            (Down, [6, 4]),
            (Across, [4, 4]),
        ],
        Ordering::Equal => [
            (Across, [4, 2]),
            (Across, [4, 6]),
            (Down, [2, 4]),
            (Down, [6, 4]),
        ],
    };
    match index {
        0 => (Flat, [4, 4]),
        1 => (Steep, [4, 4]),
        2 => (SteepBack, [4, 4]),
        3 => (FlatBack, [4, 4]),
        4..8 => straight[usize::from(index) - 4],
        8 => (Flat, [4, 2]),
        9 => (Flat, [4, 6]),
        10 => (FlatBack, [4, 2]),
        11 => (FlatBack, [4, 6]),
        12 => (Steep, [2, 4]),
        13 => (Steep, [6, 4]),
        14 => (SteepBack, [2, 4]),
        _ => (SteepBack, [6, 4]),
    }
}

/// Weights of the first prediction, of 64, for a block parted by a line.
pub(super) fn wedge(mask: &mut [u16], block: Block, index: u8, other: bool) {
    let (width, height) = (4 * block.columns(), 4 * block.rows());
    let (line, [x, y]) = line(block, index);
    let (left, top) = (32 - ((x * width) >> 3), 32 - ((y * height) >> 3));
    let weight = |x: usize, y: usize| line.weight(left + x, top + y);
    // the side with less of the top and left edge comes first
    let across: usize = (0..width).map(|x| usize::from(weight(x, 0))).sum();
    let down: usize = (1..height).map(|y| usize::from(weight(0, y))).sum();
    let count = width + height - 1;
    let flipped = (across + down + count / 2) / count < 32;
    for (y, row) in lines_mut(mask).take(height).enumerate() {
        for (x, out) in row[..width].iter_mut().enumerate() {
            let weight = u16::from(weight(x, y));
            *out = if flipped == other {
                weight
            } else {
                64 - weight
            };
        }
    }
}

/// Weights that are higher where two predictions differ. `shift` is how much finer than 8 bits they
/// are.
pub(super) fn difference(
    mask: &mut [u16],
    predictions: [&[u16]; 2],
    (width, height): (usize, usize),
    shift: u32,
    other: bool,
) {
    const MOST: i32 = i16::MAX as i32;
    let [first, second] = predictions.map(lines);
    let rows = lines_mut(mask).zip(first.zip(second));
    for (mask, (first, second)) in rows.take(height) {
        for at in (0..width).step_by(LANE) {
            let (first, second) = (load(first, at), load(second, at));
            // more than 16 bits are far above what makes 64
            let apart = first.difference(second, MOST);
            let apart = apart.most(second.difference(first, MOST));
            let weight = apart.round(shift, MOST + 1).right::<4>();
            let weight = weight.plus(Short::all(38)).least(Short::all(64));
            let left = Short::all(64).minus(weight);
            store(if other { left } else { weight }, mask, at);
        }
    }
}

/// How much a sample has of a prediction from the samples around it, of 64.
pub(super) fn fading(mode: Mode, (width, height): (usize, usize), x: usize, y: usize) -> u16 {
    #[rustfmt::skip]
    static FADING: [u8; 128] = [
        60, 58, 56, 54, 52, 50, 48, 47, 45, 44, 42, 41, 39, 38, 37, 35, 34, 33, 32, 31, 30, 29,
        28, 27, 26, 25, 24, 23, 22, 22, 21, 20, 19, 19, 18, 18, 17, 16, 16, 15, 15, 14, 14, 13,
        13, 12, 12, 12, 11, 11, 10, 10, 10, 9, 9, 9, 8, 8, 8, 8, 7, 7, 7, 7, 6, 6, 6, 6, 6, 5, 5,
        5, 5, 5, 4, 4, 4, 4, 4, 4, 4, 4, 3, 3, 3, 3, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
        2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    ];
    let at = match mode {
        Mode::Vertical => y,
        Mode::Horizontal => x,
        Mode::Smooth => x.min(y),
        _ => return 32,
    };
    FADING[at * (SIDE / width.max(height))].into()
}

/// Eight weights from `x` on, for a plane that has so much less samples than luma, whose weights are
/// in `mask`.
#[inline]
pub(super) fn weights(mask: &[u16], (across, down): (u8, u8), x: usize, y: usize) -> Short {
    let row = &mask[(y << down) * SIDE..];
    if across == 0 {
        return load(row, x);
    }
    let sums = |at: usize| {
        let first = load(row, at);
        let sums = if down == 0 {
            first
        } else {
            first.plus(load(row, at + SIDE))
        };
        sums.paired()
    };
    let [second, _] = sums(2 * x + LANE).moved(LANE / 2);
    let sums = sums(2 * x).or(second);
    sums.round(u32::from(across + down), 1 << 15)
}

/// The weights of two predictions, of 16, by how many frames away their references are.
pub(super) fn by_distance(frames: [i32; 2]) -> [i16; 2] {
    const FARTHEST: i32 = 31;
    const STEPS: [[i32; 2]; 3] = [[2, 3], [2, 5], [2, 7]];
    const WEIGHTS: [[i16; 2]; 4] = [[9, 7], [11, 5], [12, 4], [13, 3]];
    let [first, second] = frames.map(|frames| frames.abs().min(FARTHEST));
    // the farther one, by which the weights are ordered
    let order = usize::from(second <= first);
    let step = if first == 0 || second == 0 {
        3
    } else {
        let passed = |step: &[i32; 2]| {
            let (near, far) = (second * step[order], first * step[1 - order]);
            if order == 1 { near > far } else { near < far }
        };
        STEPS.iter().position(passed).unwrap_or(3)
    };
    [WEIGHTS[step][order], WEIGHTS[step][1 - order]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wedge_has_all_of_one_on_each_side() {
        let mut mask = [0; 32 * SIDE];
        let block = Block::square(3);
        // a line down through the first quarter
        wedge(&mut mask, block, 6, false);
        let row = &mask[5 * SIDE..][..32];
        let (first, last) = (row[0], row[31]);
        assert_eq!(first.abs_diff(last), 64);
        let mut turned = [0; 32 * SIDE];
        wedge(&mut turned, block, 6, true);
        assert!(mask.iter().zip(&turned).take(32).all(|(a, b)| a + b == 64));
    }

    #[test]
    fn the_nearer_reference_weighs_more() {
        assert_eq!(by_distance([1, 1]), [7, 9]);
        let [near, far] = by_distance([1, 5]);
        assert!(near > far && near + far == 16);
        let [far, near] = by_distance([5, 1]);
        assert!(near > far && near + far == 16);
    }
}
