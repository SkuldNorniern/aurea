//! What is known of a picture by place, for the blocks after others and for smoothing.

use alloc::vec::Vec;

use super::picture::Motion;
use super::sets::Sequence;
use crate::Error;
use crate::common::picture::filled;

/// How samples of a plane are changed at the end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Change {
    #[default]
    None,
    /// Those of four bands from one on.
    Band(u8),
    /// By their neighbors in a direction, see [`Change::STEPS`].
    Edge(u8),
}

impl Change {
    /// The column and the row of the neighbor before, the one behind is opposite.
    pub(super) const STEPS: [(isize, isize); 4] = [(-1, 0), (0, -1), (-1, -1), (1, -1)];
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Offsets {
    pub(super) change: Change,
    pub(super) values: [i16; 4],
}

/// A tree unit.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Unit {
    /// Tells slices and tiles apart, 0 while it was not read.
    pub(super) owner: u32,
    /// The number of its slice.
    pub(super) slice: u32,
    pub(super) offsets: [Offsets; 3],
    /// Where its blocks begin and end, those from other pictures and the others.
    pub(super) from: [u32; 2],
    pub(super) to: [u32; 2],
}

/// 8 by 8 samples of a coding unit.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cell {
    pub(super) depth: u8,
    pub(super) is_skipped: bool,
    pub(super) is_intra: bool,
    /// Whether nothing is smoothed.
    pub(super) is_kept: bool,
    pub(super) quantizer: i8,
}

/// In [`Map::modes`]: there are coefficients of luma.
pub(super) const CODED: u8 = 0x80;
/// The mode that blocks without one count as.
pub(super) const FLAT: u8 = 1;

/// Places are in units of 4 samples if nothing else is told.
#[derive(Debug, Default)]
pub(super) struct Map {
    pub(super) columns: usize,
    pub(super) rows: usize,
    /// The side of tree units as a power of two, in units of 4 samples.
    side: u8,
    unit_columns: usize,
    pub(super) units: Vec<Unit>,
    pub(super) cells: Vec<Cell>,
    pub(super) modes: Vec<u8>,
    pub(super) motion: Vec<Motion>,
    /// How much edges are smoothed: those between columns, for each second column and all rows, and
    /// those between rows, for all columns and each second row.
    pub(super) across: Vec<u8>,
    pub(super) down: Vec<u8>,
}

/// When each place of a tree unit is read.
const TURNS: [[u8; 16]; 16] = {
    let mut turns = [[0; 16]; 16];
    let mut at = 0;
    while at < 256 {
        let (mut x, mut y, mut bit) = (0, 0, 0);
        while bit < 4 {
            x |= (at >> (2 * bit) & 1) << bit;
            y |= (at >> (2 * bit + 1) & 1) << bit;
            bit += 1;
        }
        turns[y][x] = at as u8;
        at += 1;
    }
    turns
};

impl Map {
    pub(super) fn new(sequence: &Sequence) -> Result<Self, Error> {
        let (columns, rows) = (sequence.width / 4, sequence.height / 4);
        let side = sequence.units.1 - 2;
        let unit_columns = columns.div_ceil(1 << side);
        Ok(Self {
            columns,
            rows,
            side,
            unit_columns,
            units: filled(unit_columns * rows.div_ceil(1 << side), Unit::default())?,
            cells: filled(columns * rows / 4, Cell::default())?,
            modes: filled(columns * rows, FLAT)?,
            motion: filled(columns * rows, Motion::NONE)?,
            across: filled(columns * rows / 2, 0)?,
            down: filled(columns * rows / 2, 0)?,
        })
    }

    /// Forgets what another picture had.
    pub(super) fn begin(&mut self) {
        self.units.fill(Unit::default());
        self.across.fill(0);
        self.down.fill(0);
    }

    #[inline(always)]
    pub(super) fn unit(&self, x: usize, y: usize) -> &Unit {
        &self.units[(y >> self.side) * self.unit_columns + (x >> self.side)]
    }

    #[inline(always)]
    pub(super) fn cell(&self, x: usize, y: usize) -> &Cell {
        &self.cells[y / 2 * (self.columns / 2) + x / 2]
    }

    #[inline(always)]
    pub(super) fn mode(&self, x: usize, y: usize) -> u8 {
        self.modes[y * self.columns + x]
    }

    #[inline(always)]
    pub(super) fn motion(&self, x: usize, y: usize) -> &Motion {
        &self.motion[y * self.columns + x]
    }

    /// Whether a block at `from` may look at another place (6.4.1 of the specification).
    #[inline(always)]
    pub(super) fn is_there(&self, from: (usize, usize), (x, y): (isize, isize)) -> bool {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return false;
        };
        if x >= self.columns || y >= self.rows {
            return false;
        }
        let is_same = (x ^ from.0) >> self.side == 0 && (y ^ from.1) >> self.side == 0;
        if is_same {
            TURNS[y & 15][x & 15] <= TURNS[from.1 & 15][from.0 & 15]
        } else {
            self.unit(x, y).owner == self.unit(from.0, from.1).owner
        }
    }

    /// Puts a value on a block of `size` columns and rows.
    #[inline(always)]
    fn fill<T: Copy>(
        values: &mut [T],
        stride: usize,
        (x, y): (usize, usize),
        (width, height): (usize, usize),
        value: T,
    ) {
        let rows = values[y * stride..].chunks_mut(stride).take(height);
        for row in rows {
            row[x..][..width].fill(value);
        }
    }

    pub(super) fn fill_cells(&mut self, (x, y): (usize, usize), side: usize, cell: Cell) {
        let side = side / 2;
        let at = (x / 2, y / 2);
        Self::fill(&mut self.cells, self.columns / 2, at, (side, side), cell);
    }

    pub(super) fn fill_modes(&mut self, at: (usize, usize), side: usize, mode: u8) {
        Self::fill(&mut self.modes, self.columns, at, (side, side), mode);
    }

    /// Remembers that a block has coefficients of luma.
    pub(super) fn mark(&mut self, (x, y): (usize, usize), side: usize) {
        let rows = self.modes[y * self.columns..].chunks_mut(self.columns);
        for row in rows.take(side) {
            for mode in &mut row[x..x + side] {
                *mode |= CODED;
            }
        }
    }

    pub(super) fn fill_motion(&mut self, at: (usize, usize), size: (usize, usize), motion: Motion) {
        Self::fill(&mut self.motion, self.columns, at, size, motion);
    }

    /// The motion that later pictures look at, of each fourth place.
    pub(super) fn kept_motion(&self, out: &mut Vec<Motion>) {
        out.clear();
        for row in self.motion.chunks(self.columns).step_by(4) {
            out.extend(row.iter().step_by(4));
        }
    }

    /// How much the edge between two places is smoothed. `is_block` tells that blocks of coefficients
    /// end there.
    #[inline(always)]
    fn strength(&self, before: usize, after: usize, is_block: bool) -> u8 {
        let [first, second] = [before, after].map(|at| &self.motion[at]);
        let is_intra = |motion: &Motion| motion.refs == [-1; 2];
        if is_intra(first) || is_intra(second) {
            return 2;
        }
        let is_coded = is_block && (self.modes[before] | self.modes[after]) & CODED != 0;
        u8::from(is_coded || is_apart(first, second))
    }

    /// Tells how much the first column of a block is smoothed.
    pub(super) fn edge_across(&mut self, (x, y): (usize, usize), rows: usize, is_block: bool) {
        if x == 0 || !x.is_multiple_of(2) {
            return;
        }
        for y in y..y + rows {
            let at = y * self.columns + x;
            let place = y * (self.columns / 2) + x / 2;
            if self.across[place] == 0 {
                self.across[place] = self.strength(at - 1, at, is_block);
            }
        }
    }

    /// Tells how much the first row of a block is smoothed.
    pub(super) fn edge_down(&mut self, (x, y): (usize, usize), columns: usize, is_block: bool) {
        if y == 0 || !y.is_multiple_of(2) {
            return;
        }
        for x in x..x + columns {
            let at = y * self.columns + x;
            let place = y / 2 * self.columns + x;
            if self.down[place] == 0 {
                self.down[place] = self.strength(at - self.columns, at, is_block);
            }
        }
    }
}

/// Whether two blocks come from places that do not belong together.
#[inline(always)]
fn is_apart(first: &Motion, second: &Motion) -> bool {
    if first == second {
        return false;
    }
    let is_far = |one: usize, other: usize| {
        let (one, other) = (first.vectors[one], second.vectors[other]);
        one.x.abs_diff(other.x) >= 4 || one.y.abs_diff(other.y) >= 4
    };
    let of = |motion: &Motion, list: usize| motion.has(list).then_some(motion.slots[list]);
    let [a, b] = [0, 1].map(|list| of(first, list));
    let [c, d] = [0, 1].map(|list| of(second, list));
    // where a list is not used vectors are 0
    let straight = (a, b) == (c, d);
    let crossed = (a, b) == (d, c);
    match (straight, crossed) {
        (false, false) => true,
        (true, false) => is_far(0, 0) || is_far(1, 1),
        (false, true) => is_far(0, 1) || is_far(1, 0),
        (true, true) => (is_far(0, 0) || is_far(1, 1)) && (is_far(0, 1) || is_far(1, 0)),
    }
}
