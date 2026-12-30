//! Which macroblocks are beside one (6.4.12 of the specification).

use super::cell::{Cell, Place, Shape};

/// A macroblock and a row of 4 by 4 samples in it.
pub(super) type Spot = (usize, usize);

/// The macroblocks beside one that are in the same slice.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Near {
    pub(super) left: Option<Left>,
    pub(super) top: Option<usize>,
    pub(super) right: Option<usize>,
    pub(super) corner: Option<Spot>,
}

/// The macroblock at the left, or the pair of them that rows take turns in.
#[derive(Clone, Copy, Debug)]
pub(super) struct Left {
    first: usize,
    /// From the first of the pair to the second.
    step: usize,
    how: How,
}

#[derive(Clone, Copy, Debug)]
enum How {
    Same,
    /// The rows of a frame from this one on, in fields.
    InFields(usize),
    /// Every second row from this one on, in a frame.
    InFrame(usize),
}

impl Left {
    /// The macroblock beside a row of samples, and the row there.
    pub(super) fn at(self, y: usize) -> (usize, usize) {
        match self.how {
            How::Same => (self.first, y),
            How::InFields(from) => (self.first + y % 2 * self.step, (from + y) / 2),
            How::InFrame(from) => {
                let y = 2 * y + from;
                (self.first + y / 16 * self.step, y % 16)
            }
        }
    }

    /// What is beside a row of 4 by 4 samples.
    #[inline(always)]
    pub(super) fn spot(self, row: usize) -> Spot {
        if let How::Same = self.how {
            return (self.first, row);
        }
        let (cell, y) = self.at(4 * row);
        (cell, y / 4)
    }

    /// What is beside the last samples of a row of 4 by 4.
    pub(super) fn last_of(self, row: usize) -> Spot {
        let (cell, y) = self.at(4 * row + 3);
        (cell, y / 4)
    }

    /// The macroblocks beside a row of 4 by 4 samples.
    pub(super) fn both(self, row: usize) -> [usize; 2] {
        [self.at(4 * row).0, self.at(4 * row + 1).0]
    }

    /// Whether only one side is of a field.
    pub(super) const fn is_mixed(self) -> bool {
        !matches!(self.how, How::Same)
    }

    /// Both of the pair, when only one side is of a field.
    pub(super) const fn pair(self) -> [usize; 2] {
        [self.first, self.first + self.step]
    }

    pub(super) fn cell(self) -> usize {
        self.at(0).0
    }
}

/// A slice in a picture.
#[derive(Clone, Copy)]
pub(super) struct Within<'a> {
    pub(super) shape: Shape,
    pub(super) cells: &'a [Cell],
    /// `None` for any.
    pub(super) slice: Option<u16>,
}

impl Within<'_> {
    /// A macroblock some columns and rows away, if it is in the slice.
    fn there(&self, column: usize, row: usize) -> Option<usize> {
        if column >= self.shape.columns {
            return None;
        }
        let index = row * self.shape.columns + column;
        let slice = self.cells.get(index)?.slice;
        let is_there = self.slice.map_or(slice > 0, |own| own == slice);
        is_there.then_some(index)
    }

    /// The first macroblocks of the pairs at the left and above.
    pub(super) fn pairs(&self, place: Place) -> [Option<usize>; 2] {
        let row = place.row & !1;
        [
            self.there(place.column.wrapping_sub(1), row),
            row.checked_sub(2)
                .and_then(|row| self.there(place.column, row)),
        ]
    }

    pub(super) fn near(&self, place: Place, is_field: bool) -> Near {
        if self.shape.mixed {
            return self.near_mixed(place, is_field);
        }
        let Place { column, row, .. } = place;
        let left = column.wrapping_sub(1);
        let above = row.checked_sub(self.shape.step);
        let above = |column: usize| self.there(column, above?);
        Near {
            left: self.there(left, row).map(|first| Left {
                first,
                step: 0,
                how: How::Same,
            }),
            top: above(column),
            right: above(column + 1),
            corner: above(left).map(|cell| (cell, 3)),
        }
    }

    fn near_mixed(&self, place: Place, is_field: bool) -> Near {
        let Place { column, row, index } = place;
        let step = self.shape.columns;
        let is_second = row % 2 == 1;
        let pair = row - row % 2;
        let left = self.there(column.wrapping_sub(1), pair);
        let left = left.map(|first| {
            let from = usize::from(is_second);
            let (how, first) = match (is_field, self.cells[first].is_field) {
                (false, true) => (How::InFields(16 * from), first),
                (true, false) => (How::InFrame(from), first),
                _ => (How::Same, first + from * step),
            };
            Left { first, step, how }
        });
        // the second of a pair, or the first when both are of the top field
        let above = |column: usize| {
            let first = self.there(column, pair.checked_sub(2)?)?;
            let is_first = is_field && !is_second && self.cells[first].is_field;
            Some(if is_first { first } else { first + step })
        };
        if is_field || !is_second {
            return Near {
                left,
                top: above(column),
                right: above(column + 1),
                corner: above(column.wrapping_sub(1)).map(|cell| (cell, 3)),
            };
        }
        Near {
            left,
            top: Some(index - step),
            right: None,
            corner: left.map(|left| match left.how {
                How::InFields(_) => (left.first + step, 1),
                _ => (left.first - step, 3),
            }),
        }
    }
}
