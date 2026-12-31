//! What is painted, on its way from a slice to the picture.

use alloc::vec::Vec;

/// How coefficients become differences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    /// The transform of most blocks.
    Cosine,
    /// The one of small intra blocks of luma.
    Sine,
    /// They are scaled only.
    Scaled,
    /// They stay as they are.
    Lossless,
}

/// Which differences build on those beside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Steps {
    None,
    Across,
    Down,
}

/// Differences to what was predicted.
#[derive(Clone, Copy, Debug)]
pub(super) struct Residual {
    pub(super) plane: u8,
    /// The side as a power of two.
    pub(super) size: u8,
    pub(super) how: How,
    pub(super) steps: Steps,
    /// Eighths of the differences of luma that are added.
    pub(super) cross: i8,
    /// Whether those of chroma may need these.
    pub(super) is_kept: bool,
    pub(super) x: u16,
    pub(super) y: u16,
    /// How many coefficients there are.
    pub(super) count: u16,
    /// The first of them in [`Queue::words`].
    pub(super) from: u32,
}

/// A block that is predicted from the samples beside it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Intra {
    pub(super) plane: u8,
    pub(super) size: u8,
    pub(super) mode: u8,
    pub(super) sides: Sides,
    /// Whether nothing is smoothed at its first row and column.
    pub(super) is_plain: bool,
    pub(super) x: u16,
    pub(super) y: u16,
}

/// Which samples beside a block are there.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Sides {
    pub(super) left: bool,
    pub(super) top: bool,
    pub(super) corner: bool,
    /// How many are above to the right, and below to the left.
    pub(super) right: u8,
    pub(super) below: u8,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Op {
    /// A block from other pictures: its first column and row, and how many it has.
    Predict([u16; 4]),
    Intra(Intra),
    Residual(Residual),
    /// Samples as they are, one for each word from [`Residual::from`] on.
    Raw(Residual),
}

/// The blocks of a picture.
#[derive(Debug, Default)]
pub(super) struct Queue {
    /// Those that need nothing of this picture.
    pub(super) inter: Vec<Op>,
    /// Those that need the samples beside them.
    pub(super) intra: Vec<Op>,
    /// Coefficients with their places.
    pub(super) words: Vec<u32>,
}

impl Queue {
    pub(super) fn clear(&mut self) {
        self.inter.clear();
        self.intra.clear();
        self.words.clear();
    }

    #[inline(always)]
    pub(super) fn push(&mut self, place: usize, value: i32) {
        self.words
            .push((place as u32) << 16 | value as u32 & 0xFFFF);
    }

    /// How many blocks and words there are.
    pub(super) fn ends(&self) -> [u32; 2] {
        [self.inter.len() as u32, self.intra.len() as u32]
    }
}

/// The place and the value of a coefficient.
#[inline(always)]
pub(super) const fn parts(word: u32) -> (usize, i16) {
    ((word >> 16) as usize, word as i16)
}
