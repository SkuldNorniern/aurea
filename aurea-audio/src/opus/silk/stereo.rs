//! From the middle and the side of a sound to its left and right.

use super::channel::LONGEST;
use super::tables::{SIDE_FIFTHS, SIDE_PLACES, SIDE_THIRDS, SIDE_WEIGHTS};
use crate::opus::range::Range;

/// How much of the middle is in the side: of its low part, and of all.
pub(super) type Weights = [i32; 2];

pub(super) fn read_weights(range: &mut Range<'_>) -> Weights {
    let rough = range.symbol(&SIDE_PLACES);
    let mut weight = |rough: usize| {
        let place = range.symbol(&SIDE_THIRDS) + 3 * rough;
        let fifth = i32::try_from(range.symbol(&SIDE_FIFTHS)).unwrap_or(0);
        let from = SIDE_WEIGHTS[place];
        let step = ((SIDE_WEIGHTS[place + 1] - from) * 6554) >> 16;
        from + step * (2 * fifth + 1)
    };
    let low = weight(rough / 5);
    let all = weight(rough % 5);
    [low - all, all]
}

/// A frame of a channel, after the two samples before it.
pub(super) type Line = [f32; 2 + LONGEST];

/// What is kept from frame to frame.
pub(super) struct Stereo {
    middle: [f32; 2],
    side: [f32; 2],
    /// The weights of the last frame, whole and as they are used.
    last: Weights,
    weights: [f32; 2],
}

impl Stereo {
    pub(super) const fn new() -> Self {
        Self {
            middle: [0.0; 2],
            side: [0.0; 2],
            last: [0; 2],
            weights: [0.0; 2],
        }
    }

    /// The weights of the last frame.
    pub(super) fn weights(&self) -> Weights {
        self.last
    }

    /// Forgets the side, for sound that had none.
    pub(super) fn start_side(&mut self) {
        self.side = [0.0; 2];
        self.last = [0; 2];
        self.weights = [0.0; 2];
    }

    /// Puts the samples before `len` new ones in front of them. Sound of one channel comes one
    /// sample late as well, so that it can go on with two.
    pub(super) fn go_on(&mut self, middle: &mut Line, len: usize) {
        middle[..2].copy_from_slice(&self.middle);
        self.middle.copy_from_slice(&middle[len..len + 2]);
    }

    /// Turns middle and side into left and right, over 8 ms from the weights before to these.
    pub(super) fn split(
        &mut self,
        [middle, side]: [&mut Line; 2],
        weights: Weights,
        rate: usize,
        len: usize,
    ) {
        self.go_on(middle, len);
        side[..2].copy_from_slice(&self.side);
        self.side.copy_from_slice(&side[len..len + 2]);
        #[allow(clippy::cast_precision_loss)]
        let to = weights.map(|weight| weight as f32 / 8192.0);
        #[allow(clippy::cast_precision_loss)]
        let part = 1.0 / (rate * 8) as f32;
        let mut now = self.weights;
        let steps = [0, 1].map(|at| (to[at] - now[at]) * part);
        for at in 0..len {
            if at < rate * 8 {
                now = [now[0] + steps[0], now[1] + steps[1]];
            } else {
                now = to;
            }
            let [first, second, third] = [middle[at], middle[at + 1], middle[at + 2]];
            let low = (first + 2.0 * second + third) / 4.0;
            let apart = side[at + 1] + low * now[0] + second * now[1];
            // the sample before the next one is not needed any more
            middle[at] = (second + apart).clamp(-1.0, 1.0);
            side[at] = (second - apart).clamp(-1.0, 1.0);
        }
        (self.last, self.weights) = (weights, to);
        middle.copy_within(..len, 1);
        side.copy_within(..len, 1);
    }
}
