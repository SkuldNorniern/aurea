//! Reads the macroblocks of a slice (7.3.4 and 7.3.5 of the specification).

use super::cell::{Cell, Kind, Place, beside};
use super::coder::{Beside, Coded, Coder};
use super::levels::{END, Levels, Queue};
use super::motion::Around;
use super::near::{Near, Within};
use super::picture::Motion;
use super::slice::{Header, Kind as Of, Part};
use super::unit::Slice;
use crate::Error;
use crate::common::layout::Chroma;

/// What macroblocks are read into.
pub(super) struct Cells<'a> {
    pub(super) cells: &'a mut [Cell],
    pub(super) motion: &'a mut [Motion],
    pub(super) queue: &'a mut Queue,
}

/// Reads one slice.
pub(super) struct Reader<'a, C> {
    pub(super) coder: C,
    pub(super) slice: &'a Slice,
    pub(super) out: Cells<'a>,
    pub(super) place: Place,
    pub(super) near: Near,
    /// The macroblock that is read, and its vectors.
    pub(super) cell: Cell,
    pub(super) motion: Motion,
    pub(super) around: Around,
    /// How far the vectors are from what was expected, for each list.
    pub(super) steps: [[[u8; 2]; 16]; 2],
    pub(super) levels: Levels,
    pub(super) quantizer: i32,
    /// Whether the last macroblock changed the quantizer.
    has_changed: bool,
}

/// A pair of macroblocks, one above the other.
#[derive(Clone, Copy, Default)]
struct Pair {
    is_field: bool,
    /// Whether that was read, and not taken from those beside it.
    is_told: bool,
    /// Whether the second one is skipped, when that is read before the first one is done.
    second: Option<bool>,
}

impl<'a, C: Coder> Reader<'a, C> {
    pub(super) fn new(coder: C, slice: &'a Slice, out: Cells<'a>) -> Self {
        Self {
            coder,
            slice,
            out,
            place: Place::default(),
            near: Near::default(),
            cell: Cell::default(),
            motion: Motion::NONE,
            around: Around::default(),
            steps: [[[0; 2]; 16]; 2],
            levels: Levels::new(),
            quantizer: slice.header.quantizer,
            has_changed: false,
        }
    }

    pub(super) const fn header(&self) -> &'a Header {
        &self.slice.header
    }

    fn within(&self) -> Within<'_> {
        Within {
            shape: self.slice.shape,
            cells: self.out.cells,
            slice: Some(self.slice.number),
        }
    }

    /// Reads all macroblocks.
    pub(super) fn read(&mut self) -> Result<(), Error> {
        let mixed = self.slice.shape.mixed;
        let first = self.header().first << u32::from(mixed);
        let mut pair = Pair::default();
        for number in first.. {
            self.place = self.slice.shape.place(number).ok_or(Error::Damaged)?;
            let is_second = mixed && number % 2 == 1;
            if !is_second {
                pair = self.pair();
            }
            let is_skipped = self.is_skipped(&mut pair, is_second);
            if mixed && !pair.is_told && (!is_skipped || pair.second == Some(false)) {
                let beside = self.beside_pairs();
                pair.is_field = self.coder.is_field(beside);
                pair.is_told = true;
            }
            self.coder.set_field(pair.is_field);
            self.begin(pair.is_field)?;
            if is_skipped {
                self.skip()?;
            } else {
                self.whole()?;
            }
            self.end();
            // slices end behind whole pairs
            let is_whole = !mixed || is_second;
            if is_whole && self.coder.is_end()? {
                return Ok(());
            }
        }
        Err(Error::Damaged)
    }

    /// What a pair is like when it does not tell.
    fn pair(&self) -> Pair {
        let part = self.header().part;
        let is_field = if self.slice.shape.mixed {
            let within = self.within();
            let [left, top] = within.pairs(self.place);
            let beside = left.or(top);
            beside.is_some_and(|beside| within.cells[beside].is_field)
        } else {
            part.is_field()
        };
        Pair {
            is_field,
            ..Pair::default()
        }
    }

    fn beside_pairs(&self) -> Beside {
        let within = self.within();
        let [left, top] = within
            .pairs(self.place)
            .map(|pair| usize::from(pair.is_some_and(|pair| within.cells[pair].is_field)));
        left + top
    }

    fn is_skipped(&mut self, pair: &mut Pair, is_second: bool) -> bool {
        if self.header().kind == Of::Intra {
            return false;
        }
        if is_second && let Some(second) = pair.second {
            return second;
        }
        let is_skipped = self.read_skip(self.place, pair.is_field);
        if self.slice.shape.mixed && !is_second && is_skipped {
            // the first one may be of a field too, which only the second one tells
            let columns = self.slice.shape.columns;
            self.out.cells[self.place.index] = Cell {
                slice: self.slice.number,
                is_field: pair.is_field,
                is_skipped: true,
                ..Cell::default()
            };
            let below = Place {
                row: self.place.row + 1,
                index: self.place.index + columns,
                ..self.place
            };
            pair.second = Some(self.read_skip(below, pair.is_field));
        }
        is_skipped
    }

    fn read_skip(&mut self, place: Place, is_field: bool) -> bool {
        let near = self.within().near(place, is_field);
        let beside = self.beside(&near, |cell| !cell.is_skipped);
        self.coder.is_skipped(self.header().kind, beside)
    }

    /// How many of the macroblocks beside one are like that.
    fn beside(&self, near: &Near, is: impl Fn(&Cell) -> bool) -> Beside {
        let left = near
            .left
            .is_some_and(|left| is(&self.out.cells[left.cell()]));
        let top = near.top.is_some_and(|top| is(&self.out.cells[top]));
        usize::from(left) + usize::from(top)
    }

    fn begin(&mut self, is_field: bool) -> Result<(), Error> {
        let before = self.out.cells[self.place.index].slice;
        if before != 0 && before != self.slice.number {
            return Err(Error::Damaged);
        }
        self.near = self.within().near(self.place, is_field);
        self.cell = Cell {
            slice: self.slice.number,
            is_field,
            queue: self.out.queue.words.len() as u32,
            ..Cell::default()
        };
        self.motion = Motion::NONE;
        self.motion.is_field = is_field;
        Ok(())
    }

    fn end(&mut self) {
        let is_raw = self.cell.kind == Kind::Raw;
        let quantizer = if is_raw { 0 } else { self.quantizer };
        self.cell.quantizers = self.slice.quantizers(quantizer);
        self.out.queue.words.push(END);
        self.out.cells[self.place.index] = self.cell;
        self.out.motion[self.place.index] = self.motion;
    }

    fn skip(&mut self) -> Result<(), Error> {
        self.cell.is_skipped = true;
        self.has_changed = false;
        self.look_around();
        if self.header().kind == Of::One {
            self.expect_whole()
        } else {
            self.direct_whole()
        }
    }

    /// A macroblock that is not skipped.
    fn whole(&mut self) -> Result<(), Error> {
        let kind = self.header().kind;
        let beside = match kind {
            Of::Intra => self.beside(&self.near, |cell| {
                !matches!(cell.kind, Kind::Small | Kind::Large)
            }),
            // those of two references that have vectors
            _ => self.beside(&self.near, |cell| !cell.is_direct),
        };
        let code = self.coder.kind(kind, beside)?;
        let intra = match kind {
            Of::Intra => Some(code),
            Of::One => code.checked_sub(5),
            Of::Two => code.checked_sub(23),
        };
        match intra {
            Some(25) => self.raw(),
            Some(code) => self.intra(code),
            None => self.inter(code),
        }
    }

    fn raw(&mut self) -> Result<(), Error> {
        self.cell.kind = Kind::Raw;
        self.cell.coded = 0x2F;
        self.cell.flat = 7;
        self.cell.counts = [[16; 16]; 3];
        self.has_changed = false;
        let sequence = &self.slice.sequence;
        let chroma = match sequence.chroma {
            Chroma::None => 0,
            chroma => {
                let (across, down) = chroma.shifts();
                512 >> (across + down)
            }
        };
        let counts = [
            (256, sequence.depth.into()),
            (chroma, sequence.chroma_depth.into()),
        ];
        let words = &mut self.out.queue.words;
        self.coder.samples(counts, &mut |sample| words.push(sample))
    }

    fn intra(&mut self, code: u32) -> Result<(), Error> {
        self.cell.beside = self.usable();
        if code == 0 {
            self.cell.kind = Kind::Small;
            if self.slice.settings.large_transforms && self.read_large() {
                self.cell.kind = Kind::Large;
            }
            self.modes();
        } else {
            self.cell.kind = Kind::Whole;
            self.cell.modes[0] = ((code - 1) % 4) as u8;
            let luma = if code > 12 { 15 } else { 0 };
            self.cell.coded = luma | (((code - 1) / 4 % 3) << 4) as u8;
        }
        if self.slice.sequence.chroma.is_apart() {
            let beside = self.beside(&self.near, |cell| cell.chroma_mode > 0);
            self.cell.chroma_mode = self.coder.chroma_mode(beside)?;
        }
        if code == 0 {
            self.read_coded()?;
        }
        self.residual()
    }

    /// Which samples beside the macroblock may be used.
    fn usable(&self) -> u8 {
        let alone = self.slice.settings.intra_alone;
        let is = |cell: usize| !alone || self.out.cells[cell].is_intra();
        let mut usable = 0;
        if let Some(left) = self.near.left {
            for row in 0..4 {
                usable |= u8::from(left.both(row).into_iter().all(is)) << row;
            }
        }
        let others = [
            (self.near.top, beside::TOP),
            (self.near.right, beside::RIGHT),
            (self.near.corner.map(|(cell, _)| cell), beside::CORNER),
        ];
        for (cell, bit) in others {
            if cell.is_some_and(is) {
                usable |= bit;
            }
        }
        usable
    }

    pub(super) fn read_large(&mut self) -> bool {
        let beside = self.beside(&self.near, |cell| cell.is_large);
        self.cell.is_large = self.coder.is_large(beside);
        self.cell.is_large
    }

    /// How each 4 by 4 or 8 by 8 is predicted.
    fn modes(&mut self) {
        let left = |row: usize| self.near.left.map(|left| left.spot(row));
        let left: [u8; 4] =
            [0, 1, 2, 3].map(|row| self.mode_of(left(row).map(|(cell, row)| (cell, 4 * row + 3))));
        let top: [u8; 4] =
            [0, 1, 2, 3].map(|column| self.mode_of(self.near.top.map(|top| (top, 12 + column))));
        let side = if self.cell.is_large { 2 } else { 1 };
        for block in 0..16 / (side * side) {
            let (column, row) = place(block * side * side);
            let modes = &self.cell.modes;
            let before = if column > 0 {
                modes[4 * row + column - 1]
            } else {
                left[row]
            };
            let above = if row > 0 {
                modes[4 * row + column - 4]
            } else {
                top[column]
            };
            let expected = if before.min(above) == UNKNOWN {
                MEAN
            } else {
                before.min(above) - 1
            };
            let mode = match self.coder.mode() {
                None => expected,
                Some(mode) => mode + u8::from(mode >= expected),
            };
            for row in row..row + side {
                self.cell.modes[4 * row + column..][..side].fill(mode + 1);
            }
        }
        self.cell.modes = self.cell.modes.map(|mode| mode - 1);
    }

    /// One more than the mode of a block, or [`UNKNOWN`].
    fn mode_of(&self, block: Option<(usize, usize)>) -> u8 {
        let Some((cell, block)) = block else {
            return UNKNOWN;
        };
        let cell = &self.out.cells[cell];
        match cell.kind {
            Kind::Small | Kind::Large => cell.modes[block] + 1,
            Kind::Inter if self.slice.settings.intra_alone => UNKNOWN,
            _ => MEAN + 1,
        }
    }

    /// Reads which parts have coefficients.
    pub(super) fn read_coded(&mut self) -> Result<(), Error> {
        let cells = &self.out.cells;
        let has = |cell: usize, part: usize| cells[cell].coded >> part & 1 == 1;
        let left = self.near.left;
        let beside = Coded {
            left: [0, 2].map(|row| {
                left.is_none_or(|left| {
                    let (cell, row) = left.spot(row);
                    has(cell, 1 + row / 2 * 2)
                })
            }),
            top: [2, 3].map(|part| self.near.top.is_none_or(|top| has(top, part))),
            chroma: [left.map(|left| left.cell()), self.near.top]
                .map(|cell| cell.map_or(0, |cell| cells[cell].coded_chroma())),
        };
        let has_chroma = self.slice.sequence.chroma.is_apart();
        let is_intra = self.cell.is_intra();
        self.cell.coded = self.coder.coded(is_intra, has_chroma, beside)?;
        Ok(())
    }

    /// Reads the quantizer when there are coefficients.
    pub(super) fn read_quantizer(&mut self) -> Result<(), Error> {
        if self.cell.coded == 0 && self.cell.kind != Kind::Whole {
            self.has_changed = false;
            return Ok(());
        }
        let step = self.coder.quantizer_step(self.has_changed)?;
        self.has_changed = step != 0;
        let more = 6 * (i32::from(self.slice.sequence.depth) - 8);
        let count = 52 + more;
        self.quantizer = (self.quantizer + more + step).rem_euclid(count) - more;
        Ok(())
    }

    /// The field that a macroblock is of, or the frame.
    pub(super) fn part(&self) -> Part {
        let part = self.header().part;
        if self.slice.shape.mixed && self.cell.is_field {
            Part::field(self.place.row % 2)
        } else {
            part
        }
    }
}

/// The mean of the samples beside a block.
const MEAN: u8 = 2;
/// Where no mode is known, [`MEAN`] is expected.
const UNKNOWN: u8 = 0;

/// The column and the row of a 4 by 4 by its number. They go around in each 8 by 8.
#[inline(always)]
pub(super) const fn place(block: usize) -> (usize, usize) {
    (block & 1 | block >> 1 & 2, block >> 1 & 1 | block >> 2 & 2)
}
