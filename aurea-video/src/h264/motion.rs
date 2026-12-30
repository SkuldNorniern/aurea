//! Reads where the blocks of a macroblock come from (8.4.1 of the specification).

use super::cell::Cell;
use super::coder::Coder;
use super::macroblock::Reader;
use super::near::Spot;
use super::picture::Motion;
use super::slice::Kind;
use crate::Error;
use crate::common::block::Vector;

/// A block beside one: the number of its reference and its vector.
#[derive(Clone, Copy, Debug)]
pub(super) struct From {
    pub(super) reference: i8,
    pub(super) vector: Vector,
}

/// No reference in this list.
const NONE: i8 = -1;
/// No block in the slice.
const OUTSIDE: i8 = -2;

impl Default for From {
    fn default() -> Self {
        Self {
            reference: OUTSIDE,
            vector: Vector::default(),
        }
    }
}

/// The blocks beside a macroblock, for a list.
#[derive(Clone, Copy, Default)]
struct Side {
    left: [From; 4],
    /// Those above rows of the ones at the left, from the second row on.
    corners: [From; 3],
    top: [From; 4],
    right: From,
    corner: From,
    /// Whether the numbers of references are not the first, at the left and above.
    far: [[bool; 2]; 2],
    left_steps: [[u8; 2]; 4],
    top_steps: [[u8; 2]; 4],
}

#[derive(Default)]
pub(super) struct Around {
    lists: [Side; 2],
}

/// A part of a macroblock, in blocks of 4 by 4.
#[derive(Clone, Copy)]
struct Area {
    column: usize,
    row: usize,
    width: usize,
    height: usize,
}

const WHOLE: Area = Area {
    column: 0,
    row: 0,
    width: 4,
    height: 4,
};

/// Halves of a macroblock, one above the other or beside it.
const HALVES: [[Area; 2]; 2] = [
    [
        Area { height: 2, ..WHOLE },
        Area {
            row: 2,
            height: 2,
            ..WHOLE
        },
    ],
    [
        Area { width: 2, ..WHOLE },
        Area {
            column: 2,
            width: 2,
            ..WHOLE
        },
    ],
];

impl Area {
    fn cells(self) -> impl Iterator<Item = usize> {
        (self.row..self.row + self.height)
            .flat_map(move |row| (0..self.width).map(move |at| 4 * row + self.column + at))
    }

    /// The 8 by 8 it covers.
    fn parts(self) -> impl Iterator<Item = usize> {
        (0..4).filter(move |part| {
            let (column, row) = (part % 2 * 2, part / 2 * 2);
            column + 2 > self.column
                && column < self.column + self.width
                && row + 2 > self.row
                && row < self.row + self.height
        })
    }
}

/// The lists that parts of types take, a bit for each: of halves, then of an 8 by 8.
const HALF_LISTS: [[usize; 2]; 9] = [
    [1, 1],
    [2, 2],
    [1, 2],
    [2, 1],
    [1, 3],
    [2, 3],
    [3, 1],
    [3, 2],
    [3, 3],
];
const PART_LISTS: [usize; 13] = [0, 1, 2, 3, 1, 1, 2, 2, 3, 3, 1, 2, 3];
/// How many blocks of 4 by 4 a part of an 8 by 8 is wide and high.
const PART_SIDES: [(usize, usize); 13] = [
    (1, 1),
    (2, 2),
    (2, 2),
    (2, 2),
    (2, 1),
    (1, 2),
    (2, 1),
    (1, 2),
    (2, 1),
    (1, 2),
    (1, 1),
    (1, 1),
    (1, 1),
];

/// The order of blocks by row and column.
const ORDER: [u8; 16] = [0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15];

impl<C: Coder> Reader<'_, C> {
    /// Reads a macroblock that comes from other pictures.
    pub(super) fn inter(&mut self, code: u32) -> Result<(), Error> {
        self.look_around();
        let kind = self.header().kind;
        // whether all parts may have coefficients of 8 by 8
        let may_be_large = match (kind, code) {
            (Kind::Two, 0) => {
                self.direct_whole()?;
                self.slice.sequence.direct_of_corners
            }
            (Kind::Two, 22) => self.quarters(kind, false)?,
            (Kind::One, 3 | 4) => self.quarters(kind, code == 4)?,
            (Kind::One, 0) => {
                self.halves(&[WHOLE], [1; 2])?;
                true
            }
            (Kind::Two, 1..4) => {
                self.halves(&[WHOLE], [code as usize; 2])?;
                true
            }
            (Kind::One, _) => {
                self.halves(&HALVES[code as usize - 1], [1; 2])?;
                true
            }
            _ => {
                let code = code as usize - 4;
                self.halves(&HALVES[code % 2], HALF_LISTS[code / 2])?;
                true
            }
        };
        for (kept, steps) in self.cell.steps.iter_mut().zip(&self.steps) {
            for at in 0..4 {
                kept[at] = steps[12 + at];
                kept[4 + at] = steps[4 * at + 3];
            }
        }
        self.read_coded()?;
        let has_luma = self.cell.coded & 15 != 0;
        if has_luma && may_be_large && self.slice.settings.large_transforms {
            self.read_large();
        }
        self.residual()
    }

    fn halves(&mut self, areas: &[Area], lists: [usize; 2]) -> Result<(), Error> {
        for list in 0..2 {
            for (area, lists) in areas.iter().zip(lists) {
                if lists >> list & 1 == 1 {
                    let reference = self.read_reference(list, *area)?;
                    for part in area.parts() {
                        self.motion.refs[list][part] = reference;
                    }
                }
            }
        }
        for list in 0..2 {
            for (area, lists) in areas.iter().zip(lists) {
                if lists >> list & 1 == 1 {
                    let expected = self.expected_half(list, *area);
                    self.read_vector(list, *area, expected)?;
                }
            }
        }
        self.name_references();
        Ok(())
    }

    /// Reads a macroblock of four parts. Whether all of them may have coefficients of 8 by 8.
    fn quarters(&mut self, kind: Kind, only_first: bool) -> Result<bool, Error> {
        let types = self.types(kind)?;
        if self.cell.direct != 0 {
            self.direct(self.cell.direct)?;
        }
        for list in 0..2 {
            for (part, &code) in types.iter().enumerate() {
                if PART_LISTS[code] >> list & 1 == 1 {
                    self.motion.refs[list][part] = if only_first {
                        0
                    } else {
                        self.read_reference(list, quarter(part))?
                    };
                }
            }
        }
        for list in 0..2 {
            for (part, &code) in types.iter().enumerate() {
                if PART_LISTS[code] >> list & 1 == 1 {
                    self.read_part(list, quarter(part), PART_SIDES[code])?;
                }
            }
        }
        self.name_references();
        let corners = self.slice.sequence.direct_of_corners;
        Ok(types.iter().all(|&code| match code {
            0 => corners,
            _ => PART_SIDES[code] == (2, 2),
        }))
    }

    /// The types of the four parts. Those of one list come with the others.
    fn types(&mut self, kind: Kind) -> Result<[usize; 4], Error> {
        let mut types = [0; 4];
        for (part, code) in types.iter_mut().enumerate() {
            *code = match (kind, self.coder.part(kind)? as usize) {
                (Kind::One, 0) => 1,
                (Kind::One, code @ 1..3) => code + 3,
                (Kind::One, _) => 10,
                (_, code) => code,
            };
            if *code == 0 {
                self.cell.direct |= 1 << part;
            }
        }
        Ok(types)
    }

    fn read_part(
        &mut self,
        list: usize,
        of: Area,
        (width, height): (usize, usize),
    ) -> Result<(), Error> {
        for down in (0..2).step_by(height) {
            for across in (0..2).step_by(width) {
                let area = Area {
                    column: of.column + across,
                    row: of.row + down,
                    width,
                    height,
                };
                let expected = self.expected(list, area);
                self.read_vector(list, area, expected)?;
            }
        }
        Ok(())
    }

    fn read_reference(&mut self, list: usize, area: Area) -> Result<i8, Error> {
        let count = self.header().references[list];
        let is_split = self.slice.shape.mixed && self.cell.is_field;
        let count = if is_split { 2 * count } else { count };
        if count == 1 {
            return Ok(0);
        }
        let (column, row) = (area.column / 2, area.row / 2);
        let far = &self.around.lists[list].far;
        let own =
            |part: usize| self.motion.refs[list][part] > 0 && self.cell.direct >> part & 1 == 0;
        let left = if column > 0 {
            own(2 * row)
        } else {
            far[0][row]
        };
        let top = if row > 0 { own(column) } else { far[1][column] };
        let beside = usize::from(left) + 2 * usize::from(top);
        self.coder.reference(count, beside)
    }

    fn read_vector(&mut self, list: usize, area: Area, expected: Vector) -> Result<(), Error> {
        let side = &self.around.lists[list];
        let steps = &self.steps[list];
        let at = 4 * area.row + area.column;
        let left = if area.column > 0 {
            steps[at - 1]
        } else {
            side.left_steps[area.row]
        };
        let top = if area.row > 0 {
            steps[at - 4]
        } else {
            side.top_steps[area.column]
        };
        let sum = |way: usize| usize::from(left[way]) + usize::from(top[way]);
        let across = self.coder.step(false, sum(0))?;
        let down = self.coder.step(true, sum(1))?;
        let vector = Vector {
            x: expected.x.wrapping_add(across as i16),
            y: expected.y.wrapping_add(down as i16),
        };
        // more than that makes no difference
        let step = [across, down].map(|step| step.unsigned_abs().min(127) as u8);
        for at in area.cells() {
            self.motion.vectors[list][at] = vector;
            self.steps[list][at] = step;
        }
        Ok(())
    }

    /// Finds the blocks beside the macroblock.
    pub(super) fn look_around(&mut self) {
        self.steps = [[[0; 2]; 16]; 2];
        let lists = if self.header().kind == Kind::Two {
            2
        } else {
            1
        };
        for list in 0..lists {
            self.around.lists[list] = self.side(list);
        }
    }

    fn side(&self, list: usize) -> Side {
        let mut side = Side::default();
        let is_field = self.cell.is_field;
        let from = |(cell, row): Spot, column: usize| {
            scaled(&self.out.motion[cell], list, 4 * row + column, is_field)
        };
        let steps = |cell: usize, at: usize| {
            let cell = &self.out.cells[cell];
            let [x, y] = cell.steps[list][at];
            [
                x,
                match (is_field, cell.is_field) {
                    (true, false) => y / 2,
                    (false, true) => 2 * y,
                    _ => y,
                },
            ]
        };
        let is_far = |cell: usize, part: usize| {
            let there: &Cell = &self.out.cells[cell];
            let least = i8::from(there.is_field && !is_field);
            there.direct >> part & 1 == 0 && self.out.motion[cell].refs[list][part] > least
        };
        if let Some(left) = self.near.left {
            for row in 0..4 {
                let spot = left.spot(row);
                side.left[row] = from(spot, 3);
                side.left_steps[row] = steps(spot.0, 4 + spot.1);
                if row % 2 == 0 {
                    side.far[0][row / 2] = is_far(spot.0, 1 + spot.1 / 2 * 2);
                }
            }
            for (row, corner) in side.corners.iter_mut().enumerate() {
                *corner = from(left.last_of(row), 3);
            }
        }
        if let Some(top) = self.near.top {
            for column in 0..4 {
                side.top[column] = from((top, 3), column);
                side.top_steps[column] = steps(top, column);
            }
            side.far[1] = [is_far(top, 2), is_far(top, 3)];
        }
        if let Some(right) = self.near.right {
            side.right = from((right, 3), 0);
        }
        if let Some(corner) = self.near.corner {
            side.corner = from(corner, 3);
        }
        side
    }

    /// The blocks at the left, above, and behind the one above.
    fn beside_area(&self, list: usize, area: Area) -> [From; 3] {
        let side = &self.around.lists[list];
        let Area {
            column, row, width, ..
        } = area;
        let own = |column: usize, row: usize| From {
            reference: self.motion.refs[list][row / 2 * 2 + column / 2],
            vector: self.motion.vectors[list][4 * row + column],
        };
        let left = if column > 0 {
            own(column - 1, row)
        } else {
            side.left[row]
        };
        let top = if row > 0 {
            own(column, row - 1)
        } else {
            side.top[column]
        };
        let behind = column + width;
        let is_done =
            |column: usize, row: usize| ORDER[4 * row + column] < ORDER[4 * area.row + area.column];
        let after = match (row, behind) {
            (0, 4) => side.right,
            (0, _) => side.top[behind],
            (_, 4) => From::default(),
            _ if is_done(behind, row - 1) => own(behind, row - 1),
            _ => From::default(),
        };
        if after.reference != OUTSIDE {
            return [left, top, after];
        }
        let corner = match (row, column) {
            (0, 0) => side.corner,
            (0, _) => side.top[column - 1],
            (_, 0) => side.corners[row - 1],
            _ => own(column - 1, row - 1),
        };
        [left, top, corner]
    }

    /// The vector that is expected for a part (8.4.1.3).
    fn expected(&self, list: usize, area: Area) -> Vector {
        let part = area.row / 2 * 2 + area.column / 2;
        middle(self.beside_area(list, area), self.motion.refs[list][part])
    }

    /// The same for halves, which take that of one side when they come from the same picture.
    fn expected_half(&self, list: usize, area: Area) -> Vector {
        let beside = self.beside_area(list, area);
        let reference = self.motion.refs[list][area.row / 2 * 2 + area.column / 2];
        let first = match (area.width, area.height) {
            (4, 2) => Some(usize::from(area.row == 0)),
            (2, 4) => Some(if area.column == 0 { 0 } else { 2 }),
            _ => None,
        };
        match first {
            Some(at) if beside[at].reference == reference => beside[at].vector,
            _ => middle(beside, reference),
        }
    }

    /// What a skipped macroblock takes from those beside it.
    pub(super) fn expect_whole(&mut self) -> Result<(), Error> {
        let beside = self.beside_area(0, WHOLE);
        let is_still = |from: &From| {
            from.reference == OUTSIDE || from.reference == 0 && from.vector == Vector::default()
        };
        let vector = if beside[..2].iter().any(is_still) {
            Vector::default()
        } else {
            middle(beside, 0)
        };
        self.motion.refs[0] = [0; 4];
        self.motion.vectors[0] = [vector; 16];
        self.name_references();
        Ok(())
    }

    /// The references and vectors that all blocks have which do not tell theirs, from those beside the
    /// macroblock (8.4.1.2.2).
    pub(super) fn expected_near(&self) -> [From; 2] {
        let mut out = [0, 1].map(|list| {
            let beside = self.beside_area(list, WHOLE);
            let numbers = beside.iter().map(|from| from.reference.max(NONE) as u8);
            // none is the highest one that way
            let reference = numbers.min().unwrap_or_default() as i8;
            From {
                reference,
                vector: if reference >= 0 {
                    middle(beside, reference)
                } else {
                    Vector::default()
                },
            }
        });
        if out.iter().all(|from| from.reference < 0) {
            out = [From {
                reference: 0,
                vector: Vector::default(),
            }; 2];
        }
        out
    }

    /// Writes down which pictures the numbers mean.
    pub(super) fn name_references(&mut self) {
        let part = self.part();
        let is_split = self.slice.shape.mixed && self.cell.is_field;
        for list in 0..2 {
            for (id, &number) in self.motion.ids[list]
                .iter_mut()
                .zip(&self.motion.refs[list])
            {
                *id = if number < 0 {
                    0
                } else {
                    self.slice
                        .id(list, number as usize, is_split.then_some(part))
                };
            }
        }
    }
}

fn quarter(part: usize) -> Area {
    Area {
        column: part % 2 * 2,
        row: part / 2 * 2,
        width: 2,
        height: 2,
    }
}

/// A block as one of a macroblock that is of a field, or not, sees it.
#[inline(always)]
fn scaled(motion: &Motion, list: usize, at: usize, is_field: bool) -> From {
    let part = at / 8 * 2 + at % 4 / 2;
    let mut from = From {
        reference: motion.refs[list][part],
        vector: motion.vectors[list][at],
    };
    if from.reference < 0 {
        return From {
            reference: NONE,
            vector: Vector::default(),
        };
    }
    match (is_field, motion.is_field) {
        (true, false) => {
            from.reference *= 2;
            from.vector.y /= 2;
        }
        (false, true) => {
            from.reference /= 2;
            from.vector.y = from.vector.y.wrapping_mul(2);
        }
        _ => {}
    }
    from
}

/// The middle one of three vectors, or the only one of that reference.
fn middle([left, top, after]: [From; 3], reference: i8) -> Vector {
    if top.reference == OUTSIDE && after.reference == OUTSIDE && left.reference != OUTSIDE {
        return left.vector;
    }
    let all = [left, top, after];
    let mut same = all.iter().filter(|from| from.reference == reference);
    if let (Some(only), None) = (same.next(), same.next()) {
        return only.vector;
    }
    let of = |way: fn(&Vector) -> i16| {
        let [a, b, c] = all.map(|from| way(&from.vector));
        a.max(b).min(a.min(b).max(c))
    };
    Vector {
        x: of(|vector| vector.x),
        y: of(|vector| vector.y),
    }
}
