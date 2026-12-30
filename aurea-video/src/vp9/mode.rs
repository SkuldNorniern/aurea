//! How each block is predicted (6.4.5 to 6.4.20 of the specification).

use alloc::vec::Vec;

use super::block::{Cell, Motion, NEAR, NEAREST, NEW, Size, Vector, ZERO};
use super::chances::{Chances, Counts, Modes, References, SELECTED, trees};
use super::header::{Feature, Header, SWITCHABLE};
use super::neighbour::Neighbours;
use super::tables::chances::{KEY_CHROMA, KEY_LUMA};
use crate::Error;
use crate::common::bool::BoolDecoder;
use crate::common::grid::Grid;
use crate::common::window::Window;

/// What all tiles of a frame go by.
pub(super) struct Settings<'a> {
    pub(super) header: &'a Header,
    /// Cells of 8 by 8 samples.
    pub(super) columns: usize,
    pub(super) rows: usize,
    pub(super) chances: &'a Chances,
    pub(super) modes: Modes,
    /// Of the frame before, where vectors are predicted from it.
    pub(super) motion: Option<&'a Grid<Motion>>,
    pub(super) segments: Option<&'a Grid<u8>>,
}

/// Reads the modes of a tile.
pub(super) struct Reader<'a> {
    pub(super) settings: &'a Settings<'a>,
    pub(super) bools: BoolDecoder<'a>,
    pub(super) counts: Counts,
    pub(super) cells: Window<'a, Cell>,
    /// Where the tile starts and ends, in cells.
    pub(super) columns: [usize; 2],
    /// Whether the segments above and to the left were told by the frame before.
    pub(super) told_above: Vec<bool>,
    pub(super) told_left: [bool; 8],
}

/// A block and what was read for it.
pub(super) struct Block {
    /// In cells.
    pub(super) column: usize,
    pub(super) row: usize,
    pub(super) cell: Cell,
    pub(super) chroma: u8,
}

impl Block {
    /// The first of each part of a small block with two of them or four, and how far they reach.
    fn parts(&self) -> (impl Iterator<Item = usize> + use<>, usize, usize) {
        let (across, down) = self.cell.size.units();
        let (across, down) = (1 << across, 1 << down);
        let parts = (0..4).filter(move |at| at % 2 % across == 0 && at / 2 % down == 0);
        (parts, across, down)
    }
}

/// Puts `value` on a part of `values`, two by two.
fn spread<T: Copy>(values: &mut [T; 4], at: usize, (across, down): (usize, usize), value: T) {
    for y in 0..down {
        for x in 0..across {
            values[at + 2 * y + x] = value;
        }
    }
}

impl<'a> Reader<'a> {
    pub(super) fn neighbours(&self, block: &Block) -> Neighbours<'_> {
        let (column, row) = (block.column, block.row);
        Neighbours {
            above: (row > 0).then(|| self.cells.at(column, row - 1)),
            left: (column > self.columns[0]).then(|| self.cells.at(column - 1, row)),
        }
    }

    /// Reads the block of a size at a cell.
    pub(super) fn block(&mut self, column: usize, row: usize, size: Size) -> Result<Block, Error> {
        let mut block = Block {
            column,
            row,
            cell: Cell {
                size,
                ..Cell::default()
            },
            chroma: 0,
        };
        if self.settings.header.is_intra() {
            let segments = &self.settings.header.segments;
            if segments.update_map {
                block.cell.segment = self.bools.tree(&trees::SEGMENT, &segments.tree);
            }
            self.skip(&mut block);
            self.transform(&mut block, true);
            self.key_modes(&mut block);
            return Ok(block);
        }
        block.cell.segment = self.segment(&block);
        self.skip(&mut block);
        let is_inter = self.is_inter(&block);
        let told = !block.cell.skip || !is_inter;
        self.transform(&mut block, told);
        if is_inter {
            self.inter(&mut block)?;
        } else {
            self.intra(&mut block);
        }
        Ok(block)
    }

    fn feature(&self, block: &Block, feature: Feature) -> Option<i32> {
        let segments = &self.settings.header.segments;
        segments.feature(block.cell.segment, feature)
    }

    fn segment(&mut self, block: &Block) -> u8 {
        let segments = &self.settings.header.segments;
        if !segments.enabled {
            return 0;
        }
        if !segments.update_map {
            return self.segment_before(block);
        }
        if !segments.temporal {
            return self.bools.tree(&trees::SEGMENT, &segments.tree);
        }
        let above = block.column - self.columns[0];
        let left = block.row % 8;
        let context = usize::from(self.told_above[above]) + usize::from(self.told_left[left]);
        let told = self.bools.get(segments.told[context]);
        let (across, down) = block.cell.size.cells();
        let end = (above + across).min(self.told_above.len());
        self.told_above[above..end].fill(told);
        self.told_left[left..left + down].fill(told);
        if told {
            self.segment_before(block)
        } else {
            self.bools.tree(&trees::SEGMENT, &segments.tree)
        }
    }

    /// The least segment the frame before had in the block.
    fn segment_before(&self, block: &Block) -> u8 {
        let Some(segments) = self.settings.segments else {
            return 0;
        };
        let (across, down) = block.cell.size.cells();
        let columns = block.column..(block.column + across).min(self.settings.columns);
        let rows = block.row..(block.row + down).min(self.settings.rows);
        let cells = rows.flat_map(|row| columns.clone().map(move |column| (column, row)));
        let found = cells.map(|(column, row)| *segments.at(column, row)).min();
        found.unwrap_or(0)
    }

    fn skip(&mut self, block: &mut Block) {
        if self.feature(block, Feature::Skip).is_some() {
            block.cell.skip = true;
            return;
        }
        let context = self.neighbours(block).skip();
        block.cell.skip = self.bools.get(self.settings.chances.skip[context]);
        self.counts.skip[context][usize::from(block.cell.skip)] += 1;
    }

    fn is_inter(&mut self, block: &Block) -> bool {
        if let Some(reference) = self.feature(block, Feature::Reference) {
            return reference > 0;
        }
        let context = self.neighbours(block).is_inter();
        let is_inter = self.bools.get(self.settings.chances.is_inter[context]);
        self.counts.is_inter[context][usize::from(is_inter)] += 1;
        is_inter
    }

    fn transform(&mut self, block: &mut Block, told: bool) {
        let most = block.cell.size.transform();
        let mode = self.settings.modes.transform;
        if !told || mode != SELECTED || most == 0 {
            block.cell.transform = most.min(mode);
            return;
        }
        let context = self.neighbours(block).transform(most);
        let chances = self.settings.chances;
        let bools = &mut self.bools;
        block.cell.transform = match most {
            1 => bools.tree(&trees::PAIR, &chances.transform_8[context]),
            2 => bools.tree(&trees::TRANSFORM_16, &chances.transform_16[context]),
            _ => bools.tree(&trees::TRANSFORM, &chances.transform_32[context]),
        };
        let counts = &mut self.counts.transform[usize::from(most) - 1][context];
        counts[usize::from(block.cell.transform)] += 1;
    }

    /// The modes of a picture of its own.
    fn key_modes(&mut self, block: &mut Block) {
        let neighbours = self.neighbours(block);
        // DC where there is none
        let above = neighbours.above.map_or([0; 4], |cell| cell.modes);
        let left = neighbours.left.map_or([0; 4], |cell| cell.modes);
        let mut modes = [0; 4];
        if block.cell.size.is_small() {
            let (parts, across, down) = block.parts();
            for at in parts {
                let above = if at < 2 { above[2 + at] } else { modes[at - 2] };
                let left = if at % 2 == 0 {
                    left[1 + at]
                } else {
                    modes[at - 1]
                };
                let chances = &KEY_LUMA[usize::from(above)][usize::from(left)];
                let mode = self.bools.tree(&trees::MODE, chances);
                spread(&mut modes, at, (across, down), mode);
            }
        } else {
            let chances = &KEY_LUMA[usize::from(above[2])][usize::from(left[1])];
            modes = [self.bools.tree(&trees::MODE, chances); 4];
        }
        block.cell.modes = modes;
        block.cell.mode = modes[3];
        let chances = &KEY_CHROMA[usize::from(modes[3])];
        block.chroma = self.bools.tree(&trees::MODE, chances);
    }

    fn intra(&mut self, block: &mut Block) {
        if block.cell.size.is_small() {
            let (parts, across, down) = block.parts();
            for at in parts {
                let mode = self.luma_mode(0);
                spread(&mut block.cell.modes, at, (across, down), mode);
            }
        } else {
            block.cell.modes = [self.luma_mode(block.cell.size.group()); 4];
        }
        block.cell.mode = block.cell.modes[3];
        let luma = usize::from(block.cell.mode);
        block.chroma = self
            .bools
            .tree(&trees::MODE, &self.settings.chances.chroma[luma]);
        self.counts.chroma[luma][usize::from(block.chroma)] += 1;
    }

    fn luma_mode(&mut self, group: usize) -> u8 {
        let mode = self
            .bools
            .tree(&trees::MODE, &self.settings.chances.luma[group]);
        self.counts.luma[group][usize::from(mode)] += 1;
        mode
    }

    fn inter(&mut self, block: &mut Block) -> Result<(), Error> {
        self.references(block);
        let references = block.cell.references;
        let count = 1 + usize::from(references[1] > 0);
        // the nearest vector, then the one after it
        let mut found = [[Vector::default(); 2]; 2];
        let mut context = 0;
        for (at, found) in found.iter_mut().enumerate().take(count) {
            let (vectors, seen) = self.candidates(block, references[at], None);
            *found = vectors.map(|vector| self.best(block, vector));
            if at == 0 {
                context = seen;
            }
        }
        let best = found.map(|found| found[0]);
        let small = block.cell.size.is_small();
        if self.feature(block, Feature::Skip).is_some() {
            if small {
                return Err(Error::Damaged);
            }
            block.cell.mode = ZERO;
        } else if !small {
            block.cell.mode = self.inter_mode(context);
        }
        block.cell.filter = self.filter(block);
        if !small {
            for at in 0..count {
                let vector = self.vector(block.cell.mode, found[at], best[at]);
                block.cell.vectors[at] = [vector; 4];
            }
        } else {
            self.vectors_of_parts(block, context, best);
        }
        Ok(())
    }

    /// The filter between samples.
    fn filter(&mut self, block: &Block) -> u8 {
        let taps = self.settings.header.taps;
        if taps != SWITCHABLE {
            return taps;
        }
        let context = self.neighbours(block).filter();
        let chances = &self.settings.chances.filter[context];
        let filter = self.bools.tree(&trees::FILTER, chances);
        self.counts.filter[context][usize::from(filter)] += 1;
        filter
    }

    /// Reads the modes and vectors of a small block, each part after the other.
    fn vectors_of_parts(&mut self, block: &mut Block, context: usize, best: [Vector; 2]) {
        let count = 1 + usize::from(block.cell.references[1] > 0);
        let mut found = [[Vector::default(); 2]; 2];
        let (parts, across, down) = block.parts();
        for part in parts {
            block.cell.mode = self.inter_mode(context);
            if matches!(block.cell.mode, NEAREST | NEAR) {
                for (at, found) in found.iter_mut().enumerate().take(count) {
                    *found = self.candidates_of_part(block, at, part);
                }
            }
            for at in 0..count {
                let vector = self.vector(block.cell.mode, found[at], best[at]);
                spread(&mut block.cell.vectors[at], part, (across, down), vector);
            }
        }
    }

    fn inter_mode(&mut self, context: usize) -> u8 {
        let chances = &self.settings.chances.inter_mode[context];
        let mode = self.bools.tree(&trees::INTER_MODE, chances);
        self.counts.inter_mode[context][usize::from(mode)] += 1;
        NEAREST + mode
    }

    fn vector(&mut self, mode: u8, found: [Vector; 2], best: Vector) -> Vector {
        match mode {
            NEAREST => found[0],
            NEAR => found[1],
            NEW => self.moved(best),
            _ => Vector::default(),
        }
    }

    fn references(&mut self, block: &mut Block) {
        if let Some(reference) = self.feature(block, Feature::Reference) {
            block.cell.references = [reference as i8, 0];
            return;
        }
        let neighbours = self.neighbours(block);
        let Modes {
            references,
            pairing,
            ..
        } = self.settings.modes;
        let chances = self.settings.chances;
        let fixed = usize::from(self.settings.header.later[pairing.fixed as usize]);
        let contexts = [
            neighbours.compound(pairing.fixed),
            neighbours.compound_reference(pairing, 1 - fixed),
            neighbours.single_first(),
            neighbours.single_second(),
        ];
        let [compound, compound_reference, first, second] = contexts;
        let two = match references {
            References::One => false,
            References::Two => true,
            References::Told => {
                let two = self.bools.get(chances.compound[compound]);
                self.counts.compound[compound][usize::from(two)] += 1;
                two
            }
        };
        let own = &mut block.cell.references;
        if two {
            let chance = chances.compound_reference[compound_reference];
            let other = usize::from(self.bools.get(chance));
            self.counts.compound_reference[compound_reference][other] += 1;
            own[fixed] = pairing.fixed;
            own[1 - fixed] = pairing.others[other];
            return;
        }
        own[0] = 1;
        let past = self.bools.get(chances.single_reference[first][0]);
        self.counts.single_reference[first][0][usize::from(past)] += 1;
        if past {
            let alternate = self.bools.get(chances.single_reference[second][1]);
            self.counts.single_reference[second][1][usize::from(alternate)] += 1;
            own[0] = 2 + i8::from(alternate);
        }
    }
}
