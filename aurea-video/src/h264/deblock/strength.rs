//! How strongly the edges of blocks are smoothed (8.7.2.1).

use super::filter::MOST;
use crate::common::block::Vector;
use crate::h264::cell::Cell;
use crate::h264::picture::Motion;

/// How strongly each 4 samples of the edges in a macroblock are smoothed, 0 for not at all.
pub(super) type Strengths = [[u8; 4]; 4];

/// Inside macroblocks that are not predicted from others.
const INTRA: u8 = 3;

/// A macroblock at an edge.
#[derive(Clone, Copy)]
pub(super) struct Side<'a> {
    cell: &'a Cell,
    motion: &'a Motion,
    /// Which 4 by 4 have coefficients, or are in an 8 by 8 that has.
    levels: u16,
}

/// Which edge is between two macroblocks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Outer {
    Left,
    Top,
}

impl<'a> Side<'a> {
    pub(super) fn new(cell: &'a Cell, motion: &'a Motion) -> Self {
        Self {
            cell,
            motion,
            levels: levels(cell),
        }
    }

    const fn has_levels(self, at: usize) -> bool {
        self.levels >> at & 1 == 1
    }

    /// The strengths of the edges inside, those between columns and then between rows. `is_coarse` when
    /// those inside an 8 by 8 that is transformed as a whole are not smoothed in chroma either.
    pub(super) fn inside(self, is_coarse: bool) -> [Strengths; 2] {
        if self.cell.is_intra() {
            return [[[INTRA; 4]; 4]; 2];
        }
        let mut strengths = [[[0; 4]; 4]; 2];
        let is_even = is_even(self.motion);
        if is_even && self.levels == 0 {
            return strengths;
        }
        let edges = if self.cell.is_large && is_coarse {
            2..3
        } else {
            1..4
        };
        for edge in edges {
            for at in 0..4 {
                let (across, down) = (4 * at + edge, 4 * edge + at);
                strengths[0][edge][at] = self.between(across - 1, across, is_even);
                strengths[1][edge][at] = self.between(down - 4, down, is_even);
            }
        }
        strengths
    }

    #[inline(always)]
    fn between(self, before: usize, after: usize, is_even: bool) -> u8 {
        if self.has_levels(before) || self.has_levels(after) {
            return 2;
        }
        let blocks = [(self.motion, before), (self.motion, after)];
        u8::from(!is_even && moves_apart(blocks, self.cell.is_field))
    }

    /// What all of the edge to `after` is because of how both are predicted.
    fn whole(self, after: Self, outer: Outer) -> Option<u8> {
        let cells = [self.cell, after.cell];
        if !cells[0].is_intra() && !cells[1].is_intra() {
            return None;
        }
        let is_frame = !cells[0].is_field && !cells[1].is_field;
        Some(if outer == Outer::Left || is_frame {
            MOST
        } else {
            INTRA
        })
    }

    /// The strengths of the edge to `after`, by the blocks beside it.
    pub(super) fn edge(self, after: Self, outer: Outer) -> [u8; 4] {
        if let Some(strength) = self.whole(after, outer) {
            return [strength; 4];
        }
        let mut strengths = [0; 4];
        for (at, strength) in strengths.iter_mut().enumerate() {
            let blocks = match outer {
                Outer::Left => (4 * at + 3, 4 * at),
                Outer::Top => (12 + at, at),
            };
            *strength = self.step(blocks.0, (after, blocks.1));
        }
        strengths
    }

    /// The strength between two blocks of an edge at the left.
    pub(super) fn beside(self, before: usize, (after, at): (Self, usize)) -> u8 {
        let whole = self.whole(after, Outer::Left);
        whole.unwrap_or_else(|| self.step(before, (after, at)))
    }

    #[inline(always)]
    fn step(self, before: usize, (after, at): (Self, usize)) -> u8 {
        if self.has_levels(before) || after.has_levels(at) {
            return 2;
        }
        if self.cell.is_field != after.cell.is_field {
            return 1;
        }
        let blocks = [(self.motion, before), (after.motion, at)];
        u8::from(moves_apart(blocks, self.cell.is_field))
    }
}

/// Which 4 by 4 have coefficients, or are in an 8 by 8 that has, a bit for each.
fn levels(cell: &Cell) -> u16 {
    let mut found = 0;
    for (at, &count) in cell.counts[0].iter().enumerate() {
        found |= u16::from(count > 0) << at;
    }
    if cell.is_large && found > 0 {
        // columns of each two, then rows
        let columns = (found | found >> 1) & 0x5555;
        let columns = columns | columns << 1;
        let rows = (columns | columns >> 4) & 0x0F0F;
        found = rows | rows << 4;
    }
    found
}

/// Whether all blocks come from the same place.
fn is_even(motion: &Motion) -> bool {
    let mut differ = 0;
    for (vectors, refs) in motion.vectors.iter().zip(&motion.refs) {
        for vector in vectors {
            differ |= (vector.x ^ vectors[0].x) | (vector.y ^ vectors[0].y);
        }
        for number in refs {
            differ |= i16::from(number ^ refs[0]);
        }
    }
    differ == 0
}

/// Whether two blocks come from other pictures, or from places that are a sample or more apart.
#[inline(always)]
fn moves_apart([(a, from), (b, at)]: [(&Motion, usize); 2], is_field: bool) -> bool {
    let (part, other) = (from / 8 * 2 + from % 4 / 2, at / 8 * 2 + at % 4 / 2);
    let first = [a.ids[0][part], a.ids[1][part]];
    let second = [b.ids[0][other], b.ids[1][other]];
    let vectors = [a.vectors[0][from], a.vectors[1][from]];
    let others = [b.vectors[0][at], b.vectors[1][at]];
    let down = if is_field { 2 } else { 4 };
    let is_far = |a: Vector, b: Vector| a.x.abs_diff(b.x) >= 4 || a.y.abs_diff(b.y) >= down;
    // with the lists of the second one as they are, or the other way around
    let differ = |others: [Vector; 2]| {
        first[0] != 0 && is_far(vectors[0], others[0])
            || first[1] != 0 && is_far(vectors[1], others[1])
    };
    let is_same = first == second;
    let is_turned = first == [second[1], second[0]];
    match (is_same, is_turned) {
        (true, false) => differ(others),
        (true, true) => differ(others) && differ([others[1], others[0]]),
        (false, true) => differ([others[1], others[0]]),
        (false, false) => true,
    }
}
