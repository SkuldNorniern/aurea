//! What is read of a row of superblocks, for its samples to be painted by another thread.

use alloc::vec::Vec;

use super::block::Current;
use super::inter::Vector;
use super::mode::Kernels;
use super::palette::Palette;
use super::sizes::Transform;

/// The blocks of a tile that start in a row of superblocks.
#[derive(Default)]
pub(super) struct Strip {
    /// Where the tile starts and ends, in units of 4 samples.
    pub(super) columns: [usize; 2],
    pub(super) rows: [usize; 2],
    pub(super) blocks: Vec<Work>,
    pub(super) parts: Vec<Part>,
    /// The coefficients of the parts, see [`word`].
    pub(super) words: Vec<i32>,
    pub(super) palettes: Vec<Palette>,
    pub(super) others: Vec<Other>,
}

impl Strip {
    /// Of a tile, with room for as much as in one before.
    pub(super) fn new([columns, rows]: [[usize; 2]; 2], sizes: [usize; 3]) -> Self {
        let [blocks, parts, words] = sizes.map(|size| size + size / 4);
        Self {
            columns,
            rows,
            blocks: Vec::with_capacity(blocks),
            parts: Vec::with_capacity(parts),
            words: Vec::with_capacity(words),
            ..Self::default()
        }
    }

    pub(super) fn sizes(&self) -> [usize; 3] {
        [self.blocks.len(), self.parts.len(), self.words.len()]
    }
}

/// A block, and where the rest of it starts in the lists of its [`Strip`].
pub(super) struct Work {
    pub(super) current: Current,
    /// Whether a smooth block is beside it, in luma, then chroma.
    pub(super) smooth: [bool; 2],
    pub(super) parts: usize,
    pub(super) part_count: usize,
    pub(super) words: usize,
    pub(super) palette: usize,
    pub(super) others: usize,
    pub(super) other_count: usize,
    /// Whether the others are small blocks that share its chroma, and not those around it.
    pub(super) shares: bool,
}

/// Another block whose motion is used too.
#[derive(Clone, Copy)]
pub(super) struct Other {
    pub(super) reference: i8,
    pub(super) vector: Vector,
    pub(super) filters: [u8; 2],
    /// Whether it is above, or at the left.
    pub(super) above: bool,
    /// The first column or row it is used from, and for how many.
    pub(super) at: usize,
    pub(super) count: usize,
}

/// A transform of one plane, `column` and `row` in units of 4 of its samples.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub(super) plane: usize,
    pub(super) column: usize,
    pub(super) row: usize,
    pub(super) transform: Transform,
    /// Whether there are samples on, above to the right and at the left below.
    pub(super) above_right: bool,
    pub(super) below_left: bool,
    pub(super) read: Read,
}

/// Coefficients that were read.
#[derive(Clone, Copy, Default)]
pub(super) struct Read {
    /// Those that are not zero.
    pub(super) count: usize,
    /// Whether there is only the first one.
    pub(super) is_first: bool,
    /// Rows up to the last one that has any.
    pub(super) rows: usize,
    pub(super) kernels: Kernels,
}

/// Bits of a place in a transform.
const PLACE: u32 = 10;

/// A coefficient with its place. It has 20 bits and a sign at most.
#[inline(always)]
pub(super) fn word(place: u16, value: i32) -> i32 {
    value << PLACE | i32::from(place)
}

/// The place and the coefficient.
#[inline(always)]
pub(super) fn split(word: i32) -> (usize, i32) {
    ((word & ((1 << PLACE) - 1)) as usize, word >> PLACE)
}
