//! What each block leaves for those after it and for the filters. It is kept once, where the block
//! starts, and each unit of 4 by 4 samples tells how far from there it is.

use alloc::vec::Vec;

use super::frame::Cell;
use super::header::Tiles;
use super::sizes::{Block, Transform};
use crate::Error;
use crate::common::grid::Grid;
use crate::common::window::Window;

/// Shift from places in units of 4 samples to those in units.
const UNITS: (u8, u8) = (2, 2);

/// A unit in its block.
#[derive(Clone, Copy, Debug)]
struct Unit {
    /// Units from the start of the block, [`UNREAD`] before there is one.
    across: u8,
    down: u8,
    transform: Transform,
}

const UNREAD: u8 = u8::MAX;

/// Of a whole frame.
#[derive(Debug)]
pub(super) struct Cells {
    units: Grid<Unit>,
    starts: Grid<Cell>,
}

/// Of one tile.
#[derive(Debug)]
pub(super) struct Share<'a> {
    units: Window<'a, Unit>,
    starts: Window<'a, Cell>,
}

impl Cells {
    /// None of its units are read. Takes the memory of the frame `before`.
    pub(super) fn new(size: (usize, usize), before: Option<Self>) -> Result<Self, Error> {
        const NEW: Unit = Unit {
            across: UNREAD,
            down: UNREAD,
            transform: Transform::T4,
        };
        let before = before.filter(|before| (before.columns(), before.rows()) == size);
        if let Some(mut cells) = before {
            // blocks no unit tells of are never looked at
            cells.units.values.fill(NEW);
            return Ok(cells);
        }
        Ok(Self {
            units: Grid::new(size, NEW)?,
            starts: Grid::new(size, Cell::default())?,
        })
    }

    /// The segment of each unit.
    pub(super) fn segments(&self) -> Grid<u8> {
        let columns = self.columns();
        let places = (0..self.units.values.len()).map(|at| (at % columns, at / columns));
        Grid {
            values: places.map(|(x, y)| self.at(x, y).segment).collect(),
            columns,
        }
    }

    /// The block at a place, once all are read.
    #[inline(always)]
    pub(super) fn at(&self, column: usize, row: usize) -> &Cell {
        let unit = self.units.at(column, row);
        let (across, down) = (usize::from(unit.across), usize::from(unit.down));
        self.starts.at(column - across, row - down)
    }

    pub(super) fn columns(&self) -> usize {
        self.units.columns
    }

    pub(super) fn rows(&self) -> usize {
        self.units.rows()
    }

    pub(super) fn split(&mut self, tiles: &Tiles) -> Vec<Share<'_>> {
        let columns = self.units.columns;
        let units = tiles.windows(&mut self.units.values, columns, UNITS);
        let starts = tiles.windows(&mut self.starts.values, columns, UNITS);
        let shares = units.zip(starts);
        shares
            .map(|(units, starts)| Share { units, starts })
            .collect()
    }
}

impl Share<'_> {
    /// The block at a place that has been read.
    #[inline(always)]
    pub(super) fn at(&self, column: usize, row: usize) -> &Cell {
        let unit = self.units.at(column, row);
        let (across, down) = (usize::from(unit.across), usize::from(unit.down));
        self.starts.at(column - across, row - down)
    }

    /// The block at a place, `None` before it is read.
    #[inline(always)]
    pub(super) fn known(&self, column: usize, row: usize) -> Option<&Cell> {
        let is_read = self.units.at(column, row).across != UNREAD;
        is_read.then(|| self.at(column, row))
    }

    #[inline(always)]
    pub(super) fn transform(&self, column: usize, row: usize) -> Transform {
        self.units.at(column, row).transform
    }

    /// Keeps a block, as far as it is in the tile.
    pub(super) fn put(&mut self, (column, row): (usize, usize), cell: Cell) {
        let block = cell.block;
        self.starts.row_mut(column, row, 1)[0] = cell;
        let rows = self.units.below_mut(column, row).take(block.rows());
        for (down, units) in rows.enumerate() {
            for (across, unit) in units.iter_mut().take(block.columns()).enumerate() {
                *unit = Unit {
                    across: across as u8,
                    down: down as u8,
                    transform: Transform::T4,
                };
            }
        }
    }

    /// Keeps the transform of a part of a block.
    pub(super) fn put_transform(
        &mut self,
        (column, row): (usize, usize),
        block: Block,
        transform: Transform,
    ) {
        for units in self.units.below_mut(column, row).take(block.rows()) {
            for unit in units.iter_mut().take(block.columns()) {
                unit.transform = transform;
            }
        }
    }
}
