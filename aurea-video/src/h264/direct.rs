//! Vectors that are not stored (8.4.1.2 of the specification).

use super::coder::Coder;
use super::macroblock::Reader;
use super::motion::From;
use super::picture::{Kept, order};
use super::slice::Part;
use super::unit::mode;
use crate::Error;
use crate::common::block::Vector;

/// How the fields of a macroblock and of the one in the other picture go together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Same,
    /// This one is of a field, the other is not.
    ToField,
    ToFrame,
}

/// The macroblocks at the same place in the first picture of the second list.
struct Other<'a> {
    kept: &'a Kept,
    /// The macroblocks for the upper and the lower half.
    cells: [usize; 2],
    fit: Fit,
}

/// A block of another picture.
struct There {
    from: From,
    id: u32,
}

impl<'a, C: Coder> Reader<'a, C> {
    /// A macroblock without vectors.
    pub(super) fn direct_whole(&mut self) -> Result<(), Error> {
        self.cell.is_direct = true;
        self.cell.direct = 15;
        self.direct(15)
    }

    /// Finds the vectors of some 8 by 8.
    pub(super) fn direct(&mut self, parts: u8) -> Result<(), Error> {
        let other = self.other()?;
        if self.header().direct_from_near {
            self.direct_near(parts, &other);
        } else {
            self.direct_between(parts, &other);
        }
        self.name_references();
        Ok(())
    }

    /// Finds the macroblocks at the same place (8.4.1.2.1).
    fn other(&self) -> Result<Other<'a>, Error> {
        let slice = self.slice;
        let first = slice.lists[1].first().ok_or(Error::Damaged)?;
        let kept = &*first.kept;
        let columns = slice.shape.columns;
        let (row, index) = (self.place.row, self.place.index);
        let pair = index - row % 2 * columns;
        let there = kept.motion.get(pair).ok_or(Error::Damaged)?;
        let is_field = self.cell.is_field;
        let (fit, cells) = match (is_field, there.is_field) {
            (false, false) => (Fit::Same, [index; 2]),
            (true, true) => {
                let is_bottom = if kept.is_fields && first.part.is_field() {
                    first.part == Part::Bottom
                } else {
                    row % 2 == 1
                };
                (Fit::Same, [pair + usize::from(is_bottom) * columns; 2])
            }
            (true, false) => (Fit::ToField, [pair, pair + columns]),
            (false, true) => {
                let own = order(slice.orders, Part::Frame);
                let [top, bottom] = kept
                    .orders
                    .map(|order| order.wrapping_sub(own).unsigned_abs());
                (
                    Fit::ToFrame,
                    [pair + usize::from(top >= bottom) * columns; 2],
                )
            }
        };
        if cells[1] >= kept.motion.len() {
            return Err(Error::Damaged);
        }
        Ok(Other { kept, cells, fit })
    }

    /// The block of the other picture that tells one at a column and row.
    fn there(&self, other: &Other<'_>, (column, row): (usize, usize)) -> There {
        let cell = other.cells[row / 2];
        let row = match other.fit {
            Fit::Same => row,
            Fit::ToField => 2 * row % 4,
            Fit::ToFrame => self.place.row % 2 * 2 + row / 2,
        };
        let motion = &other.kept.motion[cell];
        let part = row / 2 * 2 + column / 2;
        let list = usize::from(motion.refs[0][part] < 0);
        There {
            from: From {
                reference: motion.refs[list][part],
                vector: motion.vectors[list][4 * row + column],
            },
            id: motion.ids[list][part],
        }
    }

    /// The blocks of an 8 by 8 with the one that tells each. One tells all when there is one for each
    /// corner.
    fn blocks(&self, part: usize) -> impl Iterator<Item = (usize, (usize, usize))> + use<C> {
        let corners = self.slice.sequence.direct_of_corners;
        (0..4).map(move |block| {
            let (column, row) = (part % 2 * 2 + block % 2, part / 2 * 2 + block / 2);
            let from = if corners {
                (part % 2 * 3, part / 2 * 3)
            } else {
                (column, row)
            };
            (4 * row + column, from)
        })
    }

    /// Takes the vectors of the blocks beside the macroblock, but stays where the other picture does.
    fn direct_near(&mut self, parts: u8, other: &Other<'_>) {
        let expected = self.expected_near();
        let may_stay = !self.slice.lists[1][0].is_long;
        for part in (0..4).filter(|part| parts >> part & 1 == 1) {
            for (list, from) in expected.iter().enumerate() {
                self.motion.refs[list][part] = from.reference;
            }
            for (at, block) in self.blocks(part) {
                let is_still = may_stay && {
                    let From { reference, vector } = self.there(other, block).from;
                    reference == 0 && vector.x.unsigned_abs() <= 1 && vector.y.unsigned_abs() <= 1
                };
                for (list, from) in expected.iter().enumerate() {
                    self.motion.vectors[list][at] = if is_still && from.reference == 0 {
                        Vector::default()
                    } else {
                        from.vector
                    };
                }
            }
        }
    }

    /// Takes the vectors of the other picture, as far as this one is on their way (8.4.1.2.3).
    fn direct_between(&mut self, parts: u8, other: &Other<'_>) {
        let is_split = self.slice.shape.mixed && self.cell.is_field;
        let split = is_split.then_some(self.part());
        for part in (0..4).filter(|part| parts >> part & 1 == 1) {
            for (at, block) in self.blocks(part) {
                let there = self.there(other, block);
                let number = if there.from.reference < 0 {
                    0
                } else {
                    self.same_reference(there.id, other.fit)
                };
                let mut vector = there.from.vector;
                match other.fit {
                    Fit::Same => {}
                    Fit::ToField => vector.y /= 2,
                    Fit::ToFrame => vector.y = vector.y.wrapping_mul(2),
                }
                let way = self.slice.ways[mode(split)].get(number);
                let way = way.copied().unwrap_or_default();
                let scaled = |value: i16| ((way * i32::from(value) + 128) >> 8) as i16;
                let first = Vector {
                    x: scaled(vector.x),
                    y: scaled(vector.y),
                };
                self.motion.vectors[0][at] = first;
                self.motion.vectors[1][at] = Vector {
                    x: first.x.wrapping_sub(vector.x),
                    y: first.y.wrapping_sub(vector.y),
                };
                self.motion.refs[0][part] = number as i8;
            }
            self.motion.refs[1][part] = 0;
        }
    }

    /// The number of the reference that another picture knows by `id`.
    fn same_reference(&self, id: u32, fit: Fit) -> usize {
        let part = self.part();
        let list = &self.slice.lists[0];
        let is_split = self.slice.shape.mixed && self.cell.is_field;
        if part.is_field() && !is_split {
            let id = if fit == Fit::ToField {
                id & !3 | u32::from(part.fields())
            } else {
                id
            };
            let number = list.iter().position(|reference| reference.id() == id);
            return number.unwrap_or(0);
        }
        let number = list.iter().position(|it| it.kept.id == id >> 2);
        let number = number.unwrap_or(0);
        if !is_split {
            return number;
        }
        let is_other = fit == Fit::Same && id & 3 != u32::from(part.fields());
        2 * number + usize::from(is_other)
    }
}
