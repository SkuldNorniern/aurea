//! How a band goes between more blocks and fewer, for sound that is finer in time or in pitch than
//! the blocks of the frame are.

use core::f32::consts::FRAC_1_SQRT_2;
use core::iter::zip;

use super::band::WIDEST;

/// Goes from two amplitudes `stride` apart to their sum and difference.
fn pair_up(shape: &mut [f32], stride: usize) {
    for group in shape.chunks_exact_mut(stride * 2) {
        let (first, second) = group.split_at_mut(stride);
        for (a, b) in zip(first, second) {
            let (x, y) = (*a, *b);
            (*a, *b) = ((x + y) * FRAC_1_SQRT_2, (x - y) * FRAC_1_SQRT_2);
        }
    }
}

/// Where each of `blocks` blocks goes. Those that come from a whole one are ordered by how often
/// their sign changes.
fn order(blocks: usize, from_whole: bool) -> &'static [usize] {
    match (blocks, from_whole) {
        (2, true) => &[1, 0],
        (4, true) => &[3, 0, 2, 1],
        (8, true) => &[7, 0, 4, 3, 6, 1, 5, 2],
        (16, true) => &[15, 0, 8, 7, 12, 3, 11, 4, 14, 1, 9, 6, 13, 2, 10, 5],
        _ => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15][..blocks],
    }
}

/// Puts amplitudes that take turns between blocks one block after the other, or back.
fn sort(shape: &mut [f32], blocks: usize, from_whole: bool, back: bool) {
    let mut copy = [0.0; WIDEST];
    let copy = &mut copy[..shape.len()];
    copy.copy_from_slice(shape);
    let len = shape.len() / blocks;
    for (block, place) in order(blocks, from_whole).iter().enumerate() {
        for at in 0..len {
            let (mixed, sorted) = (at * blocks + block, place * len + at);
            if back {
                shape[mixed] = copy[sorted];
            } else {
                shape[sorted] = copy[mixed];
            }
        }
    }
}

/// How the blocks of a band are changed before its shape is read.
#[derive(Clone, Copy)]
pub(super) struct Change {
    /// How often two blocks become one.
    joins: u32,
    /// How often one becomes two.
    cuts: u32,
    /// The blocks after that.
    pub(super) blocks: usize,
    from_whole: bool,
}

impl Change {
    pub(super) fn new(change: i32, blocks: usize, len: usize) -> Self {
        let joins = change.max(0).unsigned_abs();
        let after = blocks >> joins;
        let cuts = change.min(0).unsigned_abs();
        let cuts = cuts.min((len / after).trailing_zeros());
        Self {
            joins,
            cuts,
            blocks: after << cuts,
            from_whole: blocks == 1,
        }
    }

    /// The blocks to sort the amplitudes by.
    fn sorted(&self) -> usize {
        self.blocks << self.joins
    }

    pub(super) fn apply(&self, shape: &mut [f32]) {
        for at in 0..self.joins {
            pair_up(shape, 1 << at);
        }
        let first = self.blocks >> self.cuts;
        for at in 0..self.cuts {
            pair_up(shape, (first << self.joins) << at);
        }
        if self.blocks > 1 {
            sort(shape, self.sorted(), self.from_whole, false);
        }
    }

    pub(super) fn undo(&self, shape: &mut [f32]) {
        if self.blocks > 1 {
            sort(shape, self.sorted(), self.from_whole, true);
        }
        let first = self.blocks >> self.cuts;
        for at in (0..self.cuts).rev() {
            pair_up(shape, (first << self.joins) << at);
        }
        for at in 0..self.joins {
            pair_up(shape, 1 << at);
        }
    }

    /// The blocks with sound after the change, from those before.
    pub(super) fn apply_to(&self, mut sounding: u32) -> u32 {
        for _ in 0..self.joins {
            let pairs = sounding | sounding >> 1;
            sounding = (0..8).fold(0, |all, at| all | (pairs >> (2 * at) & 1) << at);
        }
        for at in 0..self.cuts {
            sounding |= sounding << (self.blocks >> (self.cuts - at));
        }
        sounding
    }

    pub(super) fn undo_to(&self, mut sounding: u32) -> u32 {
        for at in 1..=self.cuts {
            sounding |= sounding >> (self.blocks >> at);
        }
        for _ in 0..self.joins {
            sounding = (0..8).fold(0, |all, at| all | ((sounding >> at & 1) * 3) << (2 * at));
        }
        sounding & ((1 << (self.blocks >> self.cuts << self.joins)) - 1)
    }
}
