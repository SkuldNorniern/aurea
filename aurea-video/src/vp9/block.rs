//! Blocks of a frame, and what is kept of them.

/// The size of a block: 4 by 4, 4 by 8, 8 by 4, 8 by 8 and so on up to 64 by 64.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Size(u8);

/// Across and down in units of 4 samples, as powers of two, by the size.
const UNITS: [(u8, u8); 13] = [
    (0, 0),
    (0, 1),
    (1, 0),
    (1, 1),
    (1, 2),
    (2, 1),
    (2, 2),
    (2, 3),
    (3, 2),
    (3, 3),
    (3, 4),
    (4, 3),
    (4, 4),
];

/// How a square is cut, if it is.
pub(super) const ACROSS: u8 = 1;
pub(super) const DOWN: u8 = 2;
pub(super) const SPLIT: u8 = 3;

impl Size {
    /// 8 by 8.
    pub(super) const CELL: Self = Self(3);

    /// The parts of a square of 8 samples or more, as a power of two from 0 on.
    pub(super) const fn part(square: u8, partition: u8) -> Self {
        Self(3 + 3 * square - partition)
    }

    pub(super) const fn index(self) -> usize {
        self.0 as usize
    }

    /// Whether several of them make 8 by 8 samples.
    pub(super) fn is_small(self) -> bool {
        self < Self::CELL
    }

    /// Across and down in units of 4 samples, as powers of two.
    pub(super) const fn units(self) -> (u8, u8) {
        UNITS[self.0 as usize]
    }

    /// Across and down in cells of 8 by 8 samples, at least 1.
    pub(super) const fn cells(self) -> (usize, usize) {
        let (across, down) = self.units();
        (
            (1 << across) >> 1 | (across == 0) as usize,
            (1 << down) >> 1 | (down == 0) as usize,
        )
    }

    /// The largest transform in it, as a power of two of 4 samples.
    pub(super) fn transform(self) -> u8 {
        let (across, down) = self.units();
        across.min(down).min(3)
    }

    /// Which chances its luma mode is read with.
    pub(super) const fn group(self) -> usize {
        if self.0 < 9 { self.0 as usize / 3 } else { 3 }
    }
}

/// How far a block moved, in eighths of a sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Vector {
    pub(super) down: i16,
    pub(super) across: i16,
}

/// Modes of inter blocks, after the ten of intra blocks.
pub(super) const NEAREST: u8 = 10;
pub(super) const NEAR: u8 = 11;
pub(super) const ZERO: u8 = 12;
pub(super) const NEW: u8 = 13;

/// The references of a block: 0 is none, then the last picture, the golden and the alternate one.
pub(super) type Pair = [i8; 2];

/// What is known of the block that covers 8 by 8 samples.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cell {
    pub(super) size: Size,
    pub(super) skip: bool,
    /// As a power of two of 4 samples.
    pub(super) transform: u8,
    pub(super) segment: u8,
    /// The luma mode, of the last part of a small block.
    pub(super) mode: u8,
    /// The luma mode of each 4 by 4 samples of an intra block.
    pub(super) modes: [u8; 4],
    pub(super) references: Pair,
    pub(super) filter: u8,
    /// Of each reference, for each 4 by 4 samples.
    pub(super) vectors: [[Vector; 4]; 2],
}

impl Cell {
    pub(super) fn is_inter(&self) -> bool {
        self.references[0] > 0
    }
}

/// What the next frame takes from a cell.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Motion {
    pub(super) references: Pair,
    pub(super) vectors: [Vector; 2],
}
