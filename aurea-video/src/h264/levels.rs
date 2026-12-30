//! Coefficients on their way from a slice to the picture.

use alloc::vec::Vec;

/// The coefficients of a block that are not 0, by their number in its scan.
pub(super) struct Levels {
    places: [u8; 64],
    values: [i32; 64],
    count: usize,
}

impl Levels {
    pub(super) const fn new() -> Self {
        Self {
            places: [0; 64],
            values: [0; 64],
            count: 0,
        }
    }

    #[inline(always)]
    pub(super) fn clear(&mut self) {
        self.count = 0;
    }

    #[inline(always)]
    pub(super) fn push(&mut self, place: usize, value: i32) {
        let at = self.count % 64;
        self.places[at] = place as u8;
        self.values[at] = value;
        self.count = at + 1;
    }

    pub(super) const fn len(&self) -> usize {
        self.count
    }

    #[inline(always)]
    pub(super) fn iter(&self) -> impl Iterator<Item = (usize, i32)> {
        let places = self.places[..self.count].iter();
        let values = self.values[..self.count].iter();
        places
            .zip(values)
            .map(|(&place, &value)| (place.into(), value))
    }
}

/// The coefficients of the macroblocks of a slice. Each block has a word with its number and how many
/// there are, then one for each.
#[derive(Debug, Default)]
pub(super) struct Queue {
    pub(super) words: Vec<u32>,
    /// Where the block begins that is written.
    block: usize,
}

/// Behind the last block of a macroblock.
pub(super) const END: u32 = u32::MAX;

impl Queue {
    pub(super) fn begin(&mut self, block: usize) {
        self.block = self.words.len();
        self.words.push((block as u32) << 16);
    }

    #[inline(always)]
    pub(super) fn push(&mut self, place: usize, value: i32) {
        self.words.push((value as u32) << 6 | place as u32);
    }

    /// Leaves out a block without any.
    pub(super) fn end(&mut self) {
        let count = self.words.len() - self.block - 1;
        if count == 0 {
            self.words.pop();
        } else {
            self.words[self.block] |= count as u32;
        }
    }
}

/// Takes the blocks of a macroblock in turns.
#[derive(Clone, Copy)]
pub(super) struct Blocks<'a> {
    words: &'a [u32],
}

impl<'a> Blocks<'a> {
    pub(super) fn new(words: &'a [u32], from: u32) -> Self {
        Self {
            words: words.get(from as usize..).unwrap_or_default(),
        }
    }

    /// The coefficients of a block, if it has any. Blocks are asked for in order.
    #[inline(always)]
    pub(super) fn take(&mut self, block: usize) -> Option<&'a [u32]> {
        let head = *self.words.first()?;
        if head == END || head as usize >> 16 != block {
            return None;
        }
        let (words, rest) = self.words[1..].split_at((head & 0xFFFF) as usize);
        self.words = rest;
        Some(words)
    }

    /// Words that are no blocks.
    pub(super) fn raw(self) -> &'a [u32] {
        self.words
    }
}

/// The place and the value of a coefficient.
#[inline(always)]
pub(super) const fn parts(word: u32) -> (usize, i32) {
    ((word & 63) as usize, word as i32 >> 6)
}
