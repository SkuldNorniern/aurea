//! What is kept of each macroblock for those beside it and to paint it.

use core::ops::Range;

/// How a macroblock is predicted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    /// From the samples beside each 4 by 4.
    Small,
    /// From those beside each 8 by 8.
    Large,
    /// From those beside it.
    Whole,
    /// Not at all, its samples are stored.
    Raw,
    #[default]
    Inter,
}

/// A macroblock.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cell {
    /// Which slice it is in, from 1 on. 0 when it was not decoded.
    pub(super) slice: u16,
    pub(super) kind: Kind,
    pub(super) is_field: bool,
    pub(super) is_skipped: bool,
    /// Whether none of its vectors are stored.
    pub(super) is_direct: bool,
    /// Which 8 by 8 have vectors that are not stored, a bit for each.
    pub(super) direct: u8,
    /// Whether coefficients are of 8 by 8 samples.
    pub(super) is_large: bool,
    /// Which 8 by 8 of luma have coefficients, a bit for each, and above them what chroma has.
    pub(super) coded: u8,
    /// Which planes have separate DC coefficients.
    pub(super) flat: u8,
    /// The quantizers of luma and both chroma planes.
    pub(super) quantizers: [i8; 3],
    /// Whether coefficients are samples.
    pub(super) is_lossless: bool,
    pub(super) chroma_mode: u8,
    /// How each 4 by 4 is predicted. The first is the one of a whole macroblock.
    pub(super) modes: [u8; 16],
    /// Coefficients in each 4 by 4, plane by plane.
    pub(super) counts: [[u8; 16]; 3],
    /// How far vectors are from what was expected, in the last row and then the last column.
    pub(super) steps: [[[u8; 2]; 8]; 2],
    /// The samples beside it that intra prediction may use, see [`beside`].
    pub(super) beside: u8,
    /// Where its coefficients begin in those of its slice.
    pub(super) queue: u32,
}

/// Bits of [`Cell::beside`]. The lowest four are rows of 4 at the left.
pub(super) mod beside {
    pub(in super::super) const LEFT: u8 = 15;
    pub(in super::super) const TOP: u8 = 16;
    pub(in super::super) const RIGHT: u8 = 32;
    pub(in super::super) const CORNER: u8 = 64;
}

impl Cell {
    pub(super) fn is_intra(&self) -> bool {
        self.kind != Kind::Inter
    }

    /// What chroma has: nothing, only DC, or all.
    pub(super) const fn coded_chroma(&self) -> u8 {
        self.coded >> 4
    }
}

/// Which macroblocks a picture has.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shape {
    pub(super) columns: usize,
    /// Of a frame.
    pub(super) rows: usize,
    /// From a row to the one above: 2 in a field.
    pub(super) step: usize,
    /// The first row, 1 in a bottom field.
    pub(super) first: usize,
    /// Whether pairs of macroblocks may be fields.
    pub(super) mixed: bool,
}

/// Where a macroblock is. Rows of fields take turns.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Place {
    pub(super) column: usize,
    pub(super) row: usize,
    pub(super) index: usize,
}

impl Shape {
    /// The numbers of all macroblocks in some rows. When these take turns, `rows` has whole pairs.
    pub(super) const fn numbers(&self, rows: &Range<usize>) -> Range<usize> {
        let columns = self.columns;
        rows.start / self.step * columns..rows.end / self.step * columns
    }

    /// The place of a macroblock by its number in the picture.
    pub(super) fn place(&self, number: usize) -> Option<Place> {
        let (column, row) = if self.mixed {
            let pair = number / 2;
            (pair % self.columns, 2 * (pair / self.columns) + number % 2)
        } else {
            (
                number % self.columns,
                number / self.columns * self.step + self.first,
            )
        };
        (row < self.rows).then_some(Place {
            column,
            row,
            index: row * self.columns + column,
        })
    }
}
