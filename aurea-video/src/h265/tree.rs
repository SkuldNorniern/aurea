//! Reads coding units (7.3.8.4 to 7.3.8.7 of the specification).

use super::map::{Cell, FLAT};
use super::picture::Motion;
use super::queue::{How, Op, Residual, Steps};
use super::reader::Reader;
use super::sets::Raw;
use super::slice::Kind;
use super::tables::HALF_MODES;
use super::tables::contexts::{CHROMA_MODE, INTRA, LOSSLESS, MODE, PARTS, ROOT, SKIP, SPLIT};
use crate::Error;
use crate::common::layout::Chroma;
use crate::common::nal::Bits;

/// How a coding unit is cut for predictions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Cut {
    #[default]
    Whole,
    /// One above the other, the first with so many quarters.
    Down(usize),
    /// Beside each other.
    Across(usize),
    Four,
}

/// A coding unit, with places in samples.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Block {
    pub(super) x: usize,
    pub(super) y: usize,
    /// The side as a power of two.
    pub(super) size: u8,
    pub(super) cut: Cut,
    pub(super) is_intra: bool,
    pub(super) is_lossless: bool,
    /// The modes of its quarters, or of all of it as the first one.
    pub(super) modes: [u8; 4],
    /// The same for chroma, and whether they are those of luma.
    pub(super) chroma_modes: [(u8, bool); 4],
}

impl Block {
    /// The quarter that has a place, 0 if it is not cut.
    pub(super) const fn quarter(&self, x: usize, y: usize) -> usize {
        if !matches!(self.cut, Cut::Four) {
            return 0;
        }
        let half = self.size - 1;
        ((x - self.x) >> half) + 2 * ((y - self.y) >> half)
    }
}

impl Reader<'_> {
    pub(super) fn tree(
        &mut self,
        (x, y): (usize, usize),
        size: u8,
        depth: u8,
    ) -> Result<(), Error> {
        let sequence = &*self.slice.sequence;
        let side = 1 << size;
        let is_inside = x + side <= sequence.width && y + side <= sequence.height;
        let is_split = size > sequence.units.0 && (!is_inside || self.read_split((x, y), depth));
        self.begin_group((x, y), size, is_split);
        if !is_split {
            return self.read_block((x, y), size, depth);
        }
        let half = side / 2;
        for (x, y) in [(x, y), (x + half, y), (x, y + half), (x + half, y + half)] {
            if x < sequence.width && y < sequence.height {
                self.tree((x, y), size - 1, depth + 1)?;
            }
        }
        Ok(())
    }

    /// The units at the left and above, if they may be looked at.
    fn beside(&self, (x, y): (usize, usize)) -> [Option<Cell>; 2] {
        let (x, y) = (x / 4, y / 4);
        let (left, top) = ((x as isize - 1, y as isize), (x as isize, y as isize - 1));
        [left, top].map(|at| {
            let is_there = self.map.is_there((x, y), at);
            is_there.then(|| *self.map.cell(at.0 as usize, at.1 as usize))
        })
    }

    fn read_split(&mut self, at: (usize, usize), depth: u8) -> bool {
        let beside = self.beside(at).into_iter().flatten();
        let deeper = beside.filter(|cell| cell.depth > depth).count();
        self.coder.flag(SPLIT + deeper)
    }

    fn read_block(&mut self, (x, y): (usize, usize), size: u8, depth: u8) -> Result<(), Error> {
        let slice = self.slice;
        let is_lossless = slice.settings.has_lossless && self.coder.flag(LOSSLESS);
        self.cell = Block {
            x,
            y,
            size,
            is_lossless,
            ..Block::default()
        };
        let mut cell = Cell {
            depth,
            is_skipped: false,
            is_intra: slice.header.kind == Kind::Intra,
            is_kept: is_lossless,
            quantizer: 0,
        };
        let is_inter = !cell.is_intra;
        if is_inter {
            let beside = self.beside((x, y)).into_iter().flatten();
            let skipped = beside.filter(|cell| cell.is_skipped).count();
            cell.is_skipped = self.coder.flag(SKIP + skipped);
        }
        let place = (x / 4, y / 4);
        let side = 1 << size >> 2;
        self.map.fill_modes(place, side, FLAT);
        if cell.is_skipped {
            self.predict_skipped()?;
            self.edges(place, side);
        } else {
            cell.is_intra = !is_inter || self.coder.flag(INTRA);
            self.cell.is_intra = cell.is_intra;
            self.cell.cut = self.read_cut();
            if cell.is_intra {
                self.map.fill_motion(place, (side, side), Motion::NONE);
                cell.is_kept |= self.read_intra()?;
            } else {
                self.read_inter()?;
            }
        }
        cell.quantizer = self.quantizers.luma as i8;
        self.map.fill_cells(place, side, cell);
        Ok(())
    }

    fn read_cut(&mut self) -> Cut {
        let sequence = &self.slice.sequence;
        let is_least = self.cell.size == sequence.units.0;
        if self.cell.is_intra {
            return if !is_least || self.coder.flag(PARTS) {
                Cut::Whole
            } else {
                Cut::Four
            };
        }
        if self.coder.flag(PARTS) {
            return Cut::Whole;
        }
        let is_down = self.coder.flag(PARTS + 1);
        let cut = if is_down { Cut::Down } else { Cut::Across };
        if is_least {
            let is_four = !is_down && self.cell.size > 3 && !self.coder.flag(PARTS + 2);
            return if is_four { Cut::Four } else { cut(2) };
        }
        if !sequence.uneven || self.coder.flag(PARTS + 3) {
            cut(2)
        } else if self.coder.even() {
            cut(3)
        } else {
            cut(1)
        }
    }

    /// A unit from other pictures.
    fn read_inter(&mut self) -> Result<(), Error> {
        let is_merged = self.predict_all()?;
        let place = (self.cell.x / 4, self.cell.y / 4);
        let side = 1 << self.cell.size >> 2;
        if is_merged && self.cell.cut == Cut::Whole || self.coder.flag(ROOT) {
            self.transforms_all()?;
        } else {
            self.edges(place, side);
        }
        self.edges_of_parts();
        Ok(())
    }

    /// Finds how much the edges of a block that has coefficients of its own are smoothed. Places are
    /// in units of 4 samples.
    pub(super) fn edges(&mut self, (x, y): (usize, usize), side: usize) {
        if self.slice.header.smoothing.is_off {
            return;
        }
        let inside = (1 << (self.slice.sequence.units.1 - 2)) - 1;
        if x & inside != 0 || self.borders[0] {
            self.map.edge_across((x, y), side, true);
        }
        if y & inside != 0 || self.borders[1] {
            self.map.edge_down((x, y), side, true);
        }
    }

    /// The same for the edges between predictions in a unit.
    fn edges_of_parts(&mut self) {
        if self.slice.header.smoothing.is_off {
            return;
        }
        let (x, y) = (self.cell.x / 4, self.cell.y / 4);
        let side = 1 << self.cell.size >> 2;
        let (across, down) = match self.cell.cut {
            Cut::Whole => (0, 0),
            Cut::Down(first) => (0, side * first / 4),
            Cut::Across(first) => (side * first / 4, 0),
            Cut::Four => (side / 2, side / 2),
        };
        if across > 0 {
            self.map.edge_across((x + across, y), side, false);
        }
        if down > 0 {
            self.map.edge_down((x, y + down), side, false);
        }
    }

    /// A unit from the samples beside it. Gives whether its samples are kept as they are.
    fn read_intra(&mut self) -> Result<bool, Error> {
        let slice = self.slice;
        let Block { x, y, size, .. } = self.cell;
        let raw = slice.sequence.raw.as_ref().filter(|raw| {
            self.cell.cut == Cut::Whole && (raw.sizes.0..=raw.sizes.1).contains(&size)
        });
        if let Some(raw) = raw
            && self.coder.reader.end()
        {
            self.read_raw(raw)?;
            self.edges((x / 4, y / 4), 1 << size >> 2);
            return Ok(raw.is_kept);
        }
        self.read_modes();
        self.transforms_all()?;
        Ok(false)
    }

    /// Samples as they are.
    fn read_raw(&mut self, raw: &Raw) -> Result<(), Error> {
        let sequence = &self.slice.sequence;
        let bytes = self.coder.rest();
        let mut bits = Bits::over(bytes);
        for plane in 0..sequence.planes() {
            let (across, down) = sequence.shifts(plane);
            let (width, height) = (
                (1 << self.cell.size) >> across,
                (1 << self.cell.size) >> down,
            );
            let own = if plane == 0 {
                raw.depth
            } else {
                raw.chroma_depth
            };
            let shift = sequence.depth(plane) - own;
            let from = self.queue.words.len() as u32;
            for _ in 0..width * height {
                self.queue.words.push(bits.bits(own.into()) << shift);
            }
            self.queue.intra.push(Op::Raw(Residual {
                plane: plane as u8,
                size: self.cell.size - across,
                how: How::Lossless,
                steps: Steps::None,
                cross: 0,
                is_kept: false,
                x: (self.cell.x >> across) as u16,
                y: (self.cell.y >> down) as u16,
                count: (width * height) as u16,
                from,
            }));
        }
        bits.check()?;
        self.coder.skip(bits.byte());
        Ok(())
    }

    /// How luma and chroma are predicted (8.4.2 and 8.4.3).
    fn read_modes(&mut self) {
        let Block {
            x, y, size, cut, ..
        } = self.cell;
        let is_cut = cut == Cut::Four;
        let count = if is_cut { 4 } else { 1 };
        let side = 1 << size >> 2 >> usize::from(is_cut);
        let mut is_near = [false; 4];
        for near in &mut is_near[..count] {
            *near = self.coder.flag(MODE);
        }
        for (at, is_near) in is_near[..count].iter().enumerate() {
            let place = (x / 4 + at % 2 * side, y / 4 + at / 2 * side);
            let mut near = self.near_modes(place);
            let mode = if *is_near {
                near[self.coder.even_count(2)]
            } else {
                let mut mode = self.coder.evens(5) as u8;
                near.sort_unstable();
                for near in near {
                    mode += u8::from(mode >= near);
                }
                mode
            };
            self.cell.modes[at] = mode;
            self.map.fill_modes(place, side, mode);
        }
        self.read_chroma_modes(count);
    }

    fn read_chroma_modes(&mut self, count: usize) {
        let chroma = self.slice.sequence.chroma;
        if chroma == Chroma::None {
            return;
        }
        let count = if chroma == Chroma::Whole { count } else { 1 };
        for at in 0..count {
            let luma = self.cell.modes[at];
            let mut mode = luma;
            let is_own = self.coder.flag(CHROMA_MODE);
            if is_own {
                mode = [0, 26, 10, 1][self.coder.evens(2) as usize];
                if mode == luma {
                    mode = 34;
                }
            }
            if chroma == Chroma::Half {
                mode = HALF_MODES[usize::from(mode)];
            }
            self.cell.chroma_modes[at] = (mode, !is_own);
        }
    }

    /// The modes that a block most likely has.
    fn near_modes(&self, (x, y): (usize, usize)) -> [u8; 3] {
        let places = [(x as isize - 1, y as isize), (x as isize, y as isize - 1)];
        let inside = (1 << (self.slice.sequence.units.1 - 2)) - 1;
        let is_first = y & inside == 0;
        let [left, top] = places.map(|at| {
            if self.map.is_there((x, y), at) {
                self.map.mode(at.0 as usize, at.1 as usize) & 63
            } else {
                FLAT
            }
        });
        let top = if is_first { FLAT } else { top };
        if left != top {
            let third = if left != 0 && top != 0 {
                0
            } else if left != 1 && top != 1 {
                1
            } else {
                26
            };
            [left, top, third]
        } else if left < 2 {
            [0, 1, 26]
        } else {
            [left, 2 + (left + 29) % 32, 2 + (left - 1) % 32]
        }
    }
}
