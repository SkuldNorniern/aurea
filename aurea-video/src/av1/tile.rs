//! Reads a tile: its superblocks and how they are cut into blocks (5.11 of the specification).

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::mem::take;

use super::cdf::{Coefficients, Modes, Moves, Statistics};
use super::frame::{Restored, Settings, Share, Unit};
use super::header::RestorationKind;
use super::mode::Kernels;
use super::palette::Palettes;
use super::queue::Strip;
use super::residual::Levels;
use super::restore::has_pass;
use super::sizes::Block;
use super::symbols::Symbols;
use crate::Error;
use crate::common::crew::Giver;
use crate::common::picture::filled;

/// What was read at the edges of blocks, for each 4 samples of a plane: how large the coefficients
/// were, and in the highest two bits the sign of the first.
pub(super) type Edge = [Vec<u8>; 3];

/// Which 4 by 4 samples of a plane in the superblock are done, and those around it. A bit for each
/// across, the first of the column before it, for the row above and each other.
type Done = [u64; 34];

pub(super) struct Tile<'a> {
    pub(super) settings: &'a Settings,
    pub(super) frame: Share<'a>,
    pub(super) symbols: Symbols<'a>,
    pub(super) modes: Box<Modes>,
    pub(super) moves: Box<Moves>,
    pub(super) coefficients: Box<Coefficients>,
    pub(super) columns: [usize; 2],
    pub(super) rows: [usize; 2],
    pub(super) above: Edge,
    /// Of the superblock's rows.
    pub(super) left: [[u8; 32]; 3],
    pub(super) done: [Done; 3],
    pub(super) palettes: Palettes,
    pub(super) levels: Box<Levels>,
    /// Transform types in the superblock's luma.
    pub(super) kernels: Box<[[Kernels; 32]; 32]>,
    /// Whether the next block tells changes for the superblock.
    pub(super) changes: bool,
    pub(super) quantizer: u8,
    pub(super) filter: [i8; 4],
    /// What was read of the row of superblocks.
    pub(super) strip: Strip,
    /// Whether later frames start from its statistics.
    kept: bool,
    /// What the next restoration unit of each plane differs from.
    restored: [Before; 3],
}

#[derive(Clone, Copy)]
struct Before {
    taps: [[i32; 3]; 2],
    weights: [i32; 2],
}

impl Before {
    const START: Self = Self {
        taps: [[3, -7, 15]; 2],
        weights: [-32, 31],
    };
}

/// How a block is cut, in the order the specification numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    None,
    Rows,
    Columns,
    Four,
    TwoAbove,
    TwoBelow,
    TwoLeft,
    TwoRight,
    FourRows,
    FourColumns,
}

impl Cut {
    const ALL: [Self; 10] = [
        Self::None,
        Self::Rows,
        Self::Columns,
        Self::Four,
        Self::TwoAbove,
        Self::TwoBelow,
        Self::TwoLeft,
        Self::TwoRight,
        Self::FourRows,
        Self::FourColumns,
    ];
}

impl<'a> Tile<'a> {
    /// The tile of a number, with its `data`.
    pub(super) fn new(
        settings: &'a Settings,
        frame: Share<'a>,
        number: usize,
        data: &'a [u8],
    ) -> Result<Self, Error> {
        let header = &settings.header;
        let across = header.tiles.columns.count();
        let at = (number % across, number / across);
        let Statistics {
            modes,
            moves,
            coefficients,
        } = (*settings.statistics).clone();
        let edge = |plane| -> Result<Vec<u8>, Error> {
            let columns = settings.columns.next_multiple_of(32);
            filled(columns >> settings.shifts(plane).0, 0)
        };
        Ok(Self {
            settings,
            frame,
            symbols: Symbols::new(data, !header.disable_cdf_update),
            modes,
            moves,
            coefficients,
            columns: header.tiles.columns.span(at.0),
            rows: header.tiles.rows.span(at.1),
            above: [edge(0)?, edge(1)?, edge(2)?],
            left: [[0; 32]; 3],
            done: [[0; 34]; 3],
            palettes: Palettes::new(settings)?,
            levels: Levels::new(),
            kernels: Box::new([[Kernels::default(); 32]; 32]),
            changes: false,
            quantizer: header.quantizer.base,
            filter: [0; 4],
            strip: Strip::default(),
            kept: header.keeps_statistics && number == header.tiles.kept,
            restored: [Before::START; 3],
        })
    }

    /// Reads all blocks, and hands each row of superblocks on. Gives the restoration units that are
    /// in the tile, and its statistics when they are kept.
    pub(super) fn read(
        mut self,
        givers: Vec<Giver<Strip>>,
    ) -> Result<(Vec<Restored>, Option<Statistics>), Error> {
        let block = self.settings.superblock();
        let rows = (self.rows[0]..self.rows[1]).step_by(block.rows());
        let mut sizes = [0; 3];
        for (row, giver) in rows.zip(givers) {
            // as much as before is likely needed again
            self.strip = Strip::new([self.columns, self.rows], sizes);
            self.left = [[0; 32]; 3];
            for column in (self.columns[0]..self.columns[1]).step_by(block.columns()) {
                self.changes = self.settings.header.deltas.quantizer.is_some();
                self.start(column, row);
                self.read_units(column, row);
                self.read_part(column, row, block)?;
            }
            sizes = self.strip.sizes();
            giver.give(take(&mut self.strip));
        }
        let statistics = self.kept.then_some(Statistics {
            modes: self.modes,
            moves: self.moves,
            coefficients: self.coefficients,
        });
        Ok((self.frame.units, statistics))
    }

    pub(super) fn is_inside(&self, column: usize, row: usize) -> bool {
        (self.columns[0]..self.columns[1]).contains(&column)
            && (self.rows[0]..self.rows[1]).contains(&row)
    }

    /// Takes note of what is done around a superblock.
    fn start(&mut self, column: usize, row: usize) {
        let units = self.settings.superblock().columns();
        for plane in 0..self.settings.planes() {
            let (across, down) = self.settings.shifts(plane);
            let width = (self.columns[1] - column) >> across;
            let height = (self.rows[1] - row) >> down;
            let done = &mut self.done[plane];
            *done = [0; 34];
            // the one before too
            let above = (width + 1).min((units >> across) + 2);
            done[0] = (1 << above) - 1;
            let left = height.min(units >> down);
            done[1..=left].fill(1);
        }
    }

    /// Reads how a square is cut, then its blocks.
    fn read_part(&mut self, column: usize, row: usize, block: Block) -> Result<(), Error> {
        if row >= self.settings.rows || column >= self.settings.columns {
            return Ok(());
        }
        let half = block.columns() / 2;
        let cut = self.read_cut(column, row, block);
        let (across, down) = (block.across, block.down);
        // the sides are 0 only for 4 by 4, which is not cut
        let less = |side: u8, by| side.saturating_sub(by);
        let rows = Block::new(across, less(down, 1));
        let columns = Block::new(less(across, 1), down);
        let quarter = Block::new(less(across, 1), less(down, 1));
        let [right, below] = [column + half, row + half];
        match cut {
            Cut::None => self.read_blocks(&[(column, row)], block),
            Cut::Rows => self.read_blocks(&[(column, row), (column, below)], rows),
            Cut::Columns => self.read_blocks(&[(column, row), (right, row)], columns),
            Cut::Four => {
                self.read_part(column, row, quarter)?;
                self.read_part(right, row, quarter)?;
                self.read_part(column, below, quarter)?;
                self.read_part(right, below, quarter)
            }
            Cut::TwoAbove => {
                self.read_blocks(&[(column, row), (right, row)], quarter)?;
                self.read_block(column, below, rows)
            }
            Cut::TwoBelow => {
                self.read_block(column, row, rows)?;
                self.read_blocks(&[(column, below), (right, below)], quarter)
            }
            Cut::TwoLeft => {
                self.read_blocks(&[(column, row), (column, below)], quarter)?;
                self.read_block(right, row, columns)
            }
            Cut::TwoRight => {
                self.read_block(column, row, columns)?;
                self.read_blocks(&[(right, row), (right, below)], quarter)
            }
            Cut::FourRows => {
                let at = [0, 1, 2, 3].map(|at| (column, row + at * half / 2));
                self.read_blocks(&at, Block::new(across, less(down, 2)))
            }
            Cut::FourColumns => {
                let at = [0, 1, 2, 3].map(|at| (column + at * half / 2, row));
                self.read_blocks(&at, Block::new(less(across, 2), down))
            }
        }
    }

    /// Reads blocks of one size, those that start in the frame.
    fn read_blocks(&mut self, places: &[(usize, usize)], block: Block) -> Result<(), Error> {
        for &(column, row) in places {
            if row < self.settings.rows && column < self.settings.columns {
                self.read_block(column, row, block)?;
            }
        }
        Ok(())
    }

    fn read_cut(&mut self, column: usize, row: usize, block: Block) -> Cut {
        if block.across == 0 {
            return Cut::None;
        }
        let half = block.columns() / 2;
        let whole_rows = row + half < self.settings.rows;
        let whole_columns = column + half < self.settings.columns;
        if !whole_rows && !whole_columns {
            return Cut::Four;
        }
        let context = self.cut_context(column, row, block);
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        let cdf: &mut [u16] = match block.across {
            1 => &mut modes.partition_8[context],
            5 => &mut modes.partition_128[context],
            size => &mut modes.partition[usize::from(size) - 2][context],
        };
        if whole_rows && whole_columns {
            return Cut::ALL[symbols.read_any(cdf)];
        }
        let (straight, others) = if whole_columns {
            const ACROSS: [Cut; 6] = [
                Cut::Columns,
                Cut::Four,
                Cut::TwoAbove,
                Cut::TwoLeft,
                Cut::TwoRight,
                Cut::FourColumns,
            ];
            (Cut::Rows, ACROSS)
        } else {
            const DOWN: [Cut; 6] = [
                Cut::Rows,
                Cut::Four,
                Cut::TwoAbove,
                Cut::TwoBelow,
                Cut::TwoLeft,
                Cut::FourRows,
            ];
            (Cut::Columns, DOWN)
        };
        // the chance of any cut that has an edge there too
        let count = cdf.len() - 1;
        let chances = others.iter().filter(|&&cut| (cut as usize) < count);
        let chance = chances.map(|&cut| {
            let at = cut as usize;
            cdf[at] - cdf[at - 1]
        });
        if symbols.chance(chance.sum()) {
            Cut::Four
        } else {
            straight
        }
    }

    /// Whether the blocks above and at the left are smaller.
    fn cut_context(&self, column: usize, row: usize, block: Block) -> usize {
        let cells = &self.frame.cells;
        let above = row > self.rows[0] && cells.at(column, row - 1).block.across < block.across;
        let left = column > self.columns[0] && cells.at(column - 1, row).block.down < block.down;
        usize::from(left) * 2 + usize::from(above)
    }

    /// Reads how the restoration units that start in a superblock are restored.
    fn read_units(&mut self, column: usize, row: usize) {
        let settings = self.settings;
        let Some(restoration) = &settings.header.restoration else {
            return;
        };
        let size = self.settings.superblock().columns();
        let superres = settings.header.size;
        for plane in 0..settings.planes() {
            let kind = restoration.kinds[plane];
            if kind == RestorationKind::None {
                continue;
            }
            let (across, down) = settings.shifts(plane);
            let unit = restoration.units[plane] as usize;
            let (columns, rows) = settings.restoration_units(plane);
            // in samples of the picture, eighths of them across
            let first = |at: usize| (at * (4 >> down)).div_ceil(unit).min(rows);
            let eighths = superres.eighths as usize;
            let first_across = |at: usize| {
                (at * (4 >> across) * eighths)
                    .div_ceil(unit * 8)
                    .min(columns)
            };
            for y in first(row)..first(row + size) {
                for x in first_across(column)..first_across(column + size) {
                    let read = self.read_unit(plane, kind);
                    self.frame.units.push((plane, (x, y), read));
                }
            }
        }
    }

    fn read_unit(&mut self, plane: usize, kind: RestorationKind) -> Unit {
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        let kind = match kind {
            RestorationKind::Wiener if symbols.flag(&mut modes.wiener) => kind,
            RestorationKind::SelfGuided if symbols.flag(&mut modes.self_guided) => kind,
            RestorationKind::Switchable => match symbols.read(&mut modes.restoration) {
                0 => RestorationKind::None,
                1 => RestorationKind::Wiener,
                _ => RestorationKind::SelfGuided,
            },
            _ => RestorationKind::None,
        };
        let last = &mut self.restored[plane];
        match kind {
            RestorationKind::Wiener => read_wiener(symbols, last, plane > 0),
            RestorationKind::SelfGuided => read_self_guided(symbols, last),
            _ => Unit::None,
        }
    }
}

fn read_wiener(symbols: &mut Symbols<'_>, last: &mut Before, chroma: bool) -> Unit {
    const LEAST: [i32; 3] = [-5, -23, -17];
    const MOST: [i32; 3] = [10, 8, 46];
    let first = usize::from(chroma);
    let mut taps = [[0; 3]; 2];
    for (taps, last) in taps.iter_mut().zip(&mut last.taps) {
        for at in first..3 {
            taps[at] = near(symbols, (LEAST[at], MOST[at]), at as u32 + 1, last[at]);
            last[at] = taps[at];
        }
    }
    Unit::Wiener(taps)
}

fn read_self_guided(symbols: &mut Symbols<'_>, last: &mut Before) -> Unit {
    const LEAST: [i32; 2] = [-96, -32];
    const MOST: [i32; 2] = [31, 95];
    const BITS: u32 = 4;
    let set = symbols.bits(4) as usize;
    let mut weights = [0; 2];
    for at in 0..2 {
        weights[at] = if has_pass(set, at) {
            near(symbols, (LEAST[at], MOST[at]), BITS, last.weights[at])
        } else if at == 1 {
            (128 - last.weights[0]).clamp(LEAST[1], MOST[1])
        } else {
            0
        };
        last.weights[at] = weights[at];
    }
    Unit::SelfGuided { set, weights }
}

/// A value from `least` to `most` that is likely near `last`.
fn near(symbols: &mut Symbols<'_>, (least, most): (i32, i32), bits: u32, last: i32) -> i32 {
    let end = most + 1 - least;
    let last = last - least;
    let far = distance(symbols, end as u32, bits) as i32;
    // 0, then one below, one above, and so on
    let around = |last: i32| {
        if far > 2 * last {
            far
        } else if far & 1 == 1 {
            last - ((far + 1) >> 1)
        } else {
            last + (far >> 1)
        }
    };
    let value = if 2 * last <= end {
        around(last)
    } else {
        end - 1 - around(end - 1 - last)
    };
    value + least
}

/// A value below `end`, low ones in fewer bits.
fn distance(symbols: &mut Symbols<'_>, end: u32, bits: u32) -> u32 {
    let (mut passed, mut width) = (0, bits);
    loop {
        let step = 1 << width;
        if end <= passed + 3 * step {
            return symbols.below(end - passed) + passed;
        }
        if !symbols.bit() {
            return symbols.bits(width) + passed;
        }
        // the first two steps are as wide
        width += u32::from(passed > 0);
        passed += step;
    }
}
