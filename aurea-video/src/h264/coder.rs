//! What the two ways to store macroblocks have in common.

use super::levels::Levels;
use super::slice::Kind;
use crate::Error;

/// The macroblocks beside one, as far as they tell how likely something is: the left one is the lower
/// bit.
pub(super) type Beside = usize;

/// Which 8 by 8 beside a macroblock have coefficients.
#[derive(Clone, Copy, Debug)]
pub(super) struct Coded {
    /// The upper and the lower one at the left.
    pub(super) left: [bool; 2],
    pub(super) top: [bool; 2],
    /// What chroma has, at the left and above.
    pub(super) chroma: [u8; 2],
}

/// What the coefficients of a block are of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Of {
    /// DC of a whole macroblock.
    Flat,
    /// The others of such a macroblock.
    Rest,
    /// 4 by 4 samples.
    Small,
    /// 8 by 8 samples.
    Large,
    ChromaFlat,
    ChromaRest,
}

/// A block of coefficients.
#[derive(Clone, Copy, Debug)]
pub(super) struct Block {
    pub(super) of: Of,
    /// Luma, or one that is stored like it.
    pub(super) plane: usize,
    /// How many there may be.
    pub(super) most: usize,
    /// How many blocks beside it have, as [`Coder::IS_ARITHMETIC`] takes it: which of them have some,
    /// or how many they have.
    pub(super) beside: usize,
}

/// Reads the parts of macroblocks.
pub(super) trait Coder {
    const IS_ARITHMETIC: bool;

    fn is_skipped(&mut self, kind: Kind, beside: Beside) -> bool;

    fn is_field(&mut self, beside: Beside) -> bool;

    /// Tells whether the next macroblock is of a field.
    fn set_field(&mut self, _is_field: bool) {}

    /// Whether the slice ends behind a macroblock.
    fn is_end(&mut self) -> Result<bool, Error>;

    /// The type, as the tables number them for slices of `kind`. Intra ones come behind those of
    /// others.
    fn kind(&mut self, kind: Kind, beside: Beside) -> Result<u32, Error>;

    /// The type of an 8 by 8.
    fn part(&mut self, kind: Kind) -> Result<u32, Error>;

    fn is_large(&mut self, beside: Beside) -> bool;

    /// How samples are predicted. `None` for the way expected.
    fn mode(&mut self) -> Option<u8>;

    fn chroma_mode(&mut self, beside: Beside) -> Result<u8, Error>;

    /// The number of a reference of `count`.
    fn reference(&mut self, count: usize, beside: Beside) -> Result<i8, Error>;

    /// How far a vector is from the one expected, across or down. `beside` for the sum of those of
    /// the blocks beside it.
    fn step(&mut self, down: bool, beside: usize) -> Result<i32, Error>;

    /// Which 8 by 8 have coefficients, and above them what chroma has.
    fn coded(&mut self, is_intra: bool, has_chroma: bool, beside: Coded) -> Result<u8, Error>;

    fn quantizer_step(&mut self, has_changed: bool) -> Result<i32, Error>;

    /// The coefficients of a block. The place of each is its number behind the first there may be.
    fn levels(&mut self, block: Block, out: &mut Levels) -> Result<(), Error>;

    /// Stored samples of so many bits, given to `put`.
    fn samples(&mut self, counts: [(usize, u32); 2], put: &mut dyn FnMut(u32))
    -> Result<(), Error>;
}
