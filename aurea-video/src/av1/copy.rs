//! Blocks copied from elsewhere in the frame (5.11.26, 7.10.2 and 7.11.3 of the specification).

use alloc::vec::Vec;
use core::cmp::Reverse;

use super::block::Current;
use super::cdf::Modes;
use super::frame::{Cell, Vector};
use super::symbols::Symbols;
use super::tile::Tile;

/// Vectors of the blocks around one, the likeliest first.
#[derive(Default)]
struct Candidates {
    vectors: Vec<(Vector, usize)>,
}

impl Candidates {
    fn add(&mut self, cell: &Cell, weight: usize) {
        const MOST: usize = 8;
        if !cell.copied {
            return;
        }
        let known = self.vectors.iter_mut().find(|known| known.0 == cell.vector);
        if let Some(known) = known {
            known.1 += weight;
        } else if self.vectors.len() < MOST {
            self.vectors.push((cell.vector, weight));
        }
    }
}

impl Tile<'_> {
    /// Reads how far a copied block moved.
    pub(super) fn read_vector(&mut self, current: &Current) -> Vector {
        let candidates = self.candidates(current).vectors;
        let mut near = candidates.iter().take(2).map(|known| known.0);
        let size = self.superblock().rows();
        let likely = near.find(|&vector| vector != Vector::default());
        let likely = likely.unwrap_or(if current.row < self.rows[0] + size {
            // samples of the last 256 across may not be ready
            Vector {
                down: 0,
                across: -(4 * size as i32 + 256),
            }
        } else {
            Vector {
                down: -4 * size as i32,
                across: 0,
            }
        });
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        let changes = symbols.read(&mut modes.vector_joint);
        let mut change = |at: usize, told: bool| {
            if told {
                read_change(symbols, modes, at)
            } else {
                0
            }
        };
        Vector {
            down: likely.down + change(0, changes & 2 != 0),
            across: likely.across + change(1, changes & 1 != 0),
        }
    }

    fn candidates(&self, current: &Current) -> Candidates {
        let mut found = Candidates::default();
        let block = current.block;
        let (row, column) = (current.row, current.column);
        self.scan_row(current, &mut found, 1);
        self.scan_column(current, &mut found, 1);
        if block.longest() <= 4 && row > 0 {
            self.scan_point(&mut found, column + block.columns(), row - 1);
        }
        let nearest = found.vectors.len();
        if row > 0 && column > 0 {
            self.scan_point(&mut found, column - 1, row - 1);
        }
        self.scan_row(current, &mut found, 3);
        self.scan_column(current, &mut found, 3);
        if block.down > 0 {
            self.scan_row(current, &mut found, 5);
        }
        if block.across > 0 {
            self.scan_column(current, &mut found, 5);
        }
        // a stable sort, the nearest stay first
        let by_weight = |known: &(Vector, usize)| Reverse(known.1);
        found.vectors[..nearest].sort_by_key(by_weight);
        found.vectors[nearest..].sort_by_key(by_weight);
        for (vector, _) in &mut found.vectors {
            *vector = self.clamp(current, *vector);
        }
        found
    }

    /// Keeps a vector from pointing far out of the frame.
    fn clamp(&self, current: &Current, vector: Vector) -> Vector {
        const BORDER: i32 = 16;
        let near = |value: i32, at: usize, size: usize, whole: usize| {
            let border = BORDER + 4 * size as i32;
            let least = -4 * at as i32 - border;
            let most = 4 * (whole as i32 - size as i32 - at as i32) + border;
            // the end first, as the start is never above it
            value.min(most).max(least)
        };
        let (block, settings) = (current.block, self.settings);
        Vector {
            down: near(vector.down, current.row, block.rows(), settings.rows),
            across: near(
                vector.across,
                current.column,
                block.columns(),
                settings.columns,
            ),
        }
    }

    /// Looks at the blocks `by` units above.
    fn scan_row(&self, current: &Current, found: &mut Candidates, by: usize) {
        let size = current.block.columns();
        let end = size.min(self.settings.columns - current.column).min(16);
        let far = by > 1;
        let by = if far { by - current.row % 2 } else { by };
        let Some(row) = current.row.checked_sub(by) else {
            return;
        };
        let first = current.column + usize::from(far && current.column.is_multiple_of(2));
        let mut at = 0;
        while at < end && self.is_inside(first + at, row) {
            let cell = self.frame.cells.at(first + at, row);
            let len = seen(size, cell.block.columns(), far);
            found.add(cell, 2 * len);
            at += len;
        }
    }

    /// Looks at the blocks `by` units to the left.
    fn scan_column(&self, current: &Current, found: &mut Candidates, by: usize) {
        let size = current.block.rows();
        let end = size.min(self.settings.rows - current.row).min(16);
        let far = by > 1;
        let by = if far { by - current.column % 2 } else { by };
        let Some(column) = current.column.checked_sub(by) else {
            return;
        };
        let first = current.row + usize::from(far && current.row.is_multiple_of(2));
        let mut at = 0;
        while at < end && self.is_inside(column, first + at) {
            let cell = self.frame.cells.at(column, first + at);
            let len = seen(size, cell.block.rows(), far);
            found.add(cell, 2 * len);
            at += len;
        }
    }

    fn scan_point(&self, found: &mut Candidates, column: usize, row: usize) {
        if self.is_inside(column, row) {
            let cell = self.frame.cells.at(column, row);
            if cell.known {
                found.add(cell, 4);
            }
        }
    }

    /// Copies the samples.
    pub(super) fn copy(&mut self, current: &Current) {
        let planes = if current.chroma { 3 } else { 1 };
        for plane in 0..planes {
            let shifts = self.settings.shifts(plane);
            let size = current.block.on_plane(shifts);
            let across = Way {
                at: 4 * (current.column >> shifts.0),
                len: 4 * size.columns(),
                tile: self.columns.map(|at| (4 * at) >> shifts.0),
                by: current.vector.across,
                shift: shifts.0,
            };
            let down = Way {
                at: 4 * (current.row >> shifts.1),
                len: 4 * size.rows(),
                tile: self.rows.map(|at| (4 * at) >> shifts.1),
                by: current.vector.down,
                shift: shifts.1,
            };
            let plane = &mut self.frame.planes[plane];
            for y in 0..down.len {
                let [first, second] = down.samples(y);
                let mut line = [0; 128];
                for (x, out) in line[..across.len].iter_mut().enumerate() {
                    let [left, right] = across.samples(x);
                    let sum = u32::from(*plane.at(left, first))
                        + u32::from(*plane.at(right, first))
                        + u32::from(*plane.at(left, second))
                        + u32::from(*plane.at(right, second));
                    *out = ((sum + 2) >> 2) as u16;
                }
                plane
                    .row_mut(across.at, down.at + y, across.len)
                    .copy_from_slice(&line[..across.len]);
            }
        }
    }
}

/// One direction of a copied block.
struct Way {
    at: usize,
    len: usize,
    /// Where the tile starts and ends. Nothing is copied from out of it.
    tile: [usize; 2],
    /// How far it moved, in samples of luma.
    by: i32,
    shift: u8,
}

impl Way {
    /// The two samples between which the one `at` is, or the same one twice.
    fn samples(&self, at: usize) -> [usize; 2] {
        let place = (self.at + at) as i32 + (self.by >> self.shift);
        let between = self.shift > 0 && self.by & 1 == 1;
        let [first, end] = self.tile.map(|at| at as i32);
        [place, place + i32::from(between)].map(|at| at.clamp(first, end - 1) as usize)
    }
}

/// How many units a scan passes with a block of `other`.
fn seen(size: usize, other: usize, far: bool) -> usize {
    let least = if size >= 16 {
        4
    } else if far {
        2
    } else {
        1
    };
    size.min(other).max(least)
}

/// Reads a change that is not 0, in samples.
fn read_change(symbols: &mut Symbols<'_>, modes: &mut Modes, at: usize) -> i32 {
    let negative = symbols.flag(&mut modes.vector_sign[at]);
    let class = symbols.read(&mut modes.vector_class[at]);
    let size = if class == 0 {
        i32::from(symbols.flag(&mut modes.vector_unit[at])) + 1
    } else {
        let bits = modes.vector_bits[at][..class].iter_mut().enumerate();
        let size = bits.fold(0, |size, (bit, cdf)| {
            size | i32::from(symbols.flag(cdf)) << bit
        });
        (1 << class) + size + 1
    };
    if negative { -size } else { size }
}
