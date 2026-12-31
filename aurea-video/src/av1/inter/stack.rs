//! Vectors a block likely has, from those around it (7.10.2 of the specification).

use super::super::block::Current;
use super::super::cells::Share;
use super::super::frame::{Cell, Settings};
use super::super::header::{Global, Motion, PRECISION};
use super::super::predict::signed_round;
use super::super::sizes::Block;
use super::super::tile::Tile;
use super::vector::Vector;

/// The vectors for both references. Blocks with one use the first.
type Pair = [Vector; 2];

/// Most that are found around a block.
const MOST: usize = 8;
/// What the ones right beside the block weigh more.
const NEAR: u16 = 640;

/// The likely vectors, the likeliest first.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Stack {
    pairs: [Pair; MOST],
    weights: [u16; MOST],
    /// How many were found. There may be more in `pairs`.
    pub(super) count: usize,
    /// How the whole frame moved here.
    pub(super) global: Pair,
    pub(super) contexts: Contexts,
}

/// Which statistics tell how the vectors of a block are coded.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Contexts {
    pub(super) new: usize,
    pub(super) global: usize,
    pub(super) near: usize,
}

impl Contexts {
    /// Of blocks with two references.
    pub(super) fn both(self) -> usize {
        const BOTH: [[u8; 5]; 3] = [[0, 1, 1, 1, 1], [1, 2, 3, 4, 4], [4, 4, 5, 6, 7]];
        BOTH[self.near / 2][self.new.min(4)].into()
    }
}

impl Stack {
    pub(super) fn pair(&self, at: usize) -> Pair {
        self.pairs[at]
    }

    /// Which statistics tell whether a further one than `at` is used.
    pub(super) fn further_context(&self, at: usize) -> usize {
        if at + 1 >= self.count {
            0
        } else if self.weights[at] < NEAR {
            2
        } else {
            usize::from(self.weights[at + 1] < NEAR)
        }
    }

    fn add(&mut self, pair: Pair, weight: u16) {
        let known = self.pairs[..self.count].iter().position(|&own| own == pair);
        if let Some(at) = known {
            self.weights[at] += weight;
        } else if self.count < MOST {
            self.pairs[self.count] = pair;
            self.weights[self.count] = weight;
            self.count += 1;
        }
    }

    /// Puts the heaviest first. Alike ones stay as they are.
    fn sort(&mut self, start: usize, end: usize) {
        for at in start + 1..end {
            for at in (start + 1..=at).rev() {
                if self.weights[at - 1] >= self.weights[at] {
                    break;
                }
                self.weights.swap(at - 1, at);
                self.pairs.swap(at - 1, at);
            }
        }
    }
}

/// Which side of a block was matched.
#[derive(Clone, Copy, Default)]
struct Matches {
    above: bool,
    left: bool,
}

impl Matches {
    fn count(self) -> usize {
        usize::from(self.above) + usize::from(self.left)
    }
}

struct Search<'a> {
    settings: &'a Settings,
    cells: &'a Share<'a>,
    /// Where the tile starts and ends.
    columns: [usize; 2],
    rows: [usize; 2],
    column: usize,
    row: usize,
    block: Block,
    references: [i8; 2],
    /// How many frames before this one they are shown.
    since: [i32; 2],
    stack: Stack,
    matches: Matches,
    /// Whether one was not as those around it.
    new: bool,
}

impl Tile<'_> {
    /// Finds the likely vectors of a block for its references.
    pub(super) fn likely_vectors(&self, current: &Current) -> Stack {
        let references = current.inter.references;
        let mut search = Search {
            settings: self.settings,
            cells: &self.frame.cells,
            columns: self.columns,
            rows: self.rows,
            column: current.column,
            row: current.row,
            block: current.block,
            references,
            since: references.map(|reference| self.settings.since(reference)),
            stack: Stack::default(),
            matches: Matches::default(),
            new: false,
        };
        search.stack.global = references.map(|reference| search.global(reference));
        search.run();
        search.stack
    }
}

impl<'a> Search<'a> {
    fn has_two(&self) -> bool {
        self.references[1] > 0
    }

    /// How the whole frame moved from a reference, in the middle of the block.
    fn global(&self, reference: i8) -> Vector {
        let header = &self.settings.header;
        let Some(global) = usize::try_from(reference)
            .ok()
            .and_then(|at| header.global.get(at))
        else {
            return Vector::default();
        };
        let middle = |at: usize, units: usize| (4 * at + 2 * units) as i32 - 1;
        let x = middle(self.column, self.block.columns());
        let y = middle(self.row, self.block.rows());
        moved(global, (x, y), header.motion.precise).lowered(&header.motion)
    }

    fn run(&mut self) {
        let block = self.block;
        self.scan_row(1);
        self.scan_column(1);
        if block.longest() <= 4 {
            self.scan_point(self.column + block.columns());
        }
        let (near, new) = (self.matches, self.new);
        let nearest = self.stack.count;
        for weight in &mut self.stack.weights[..nearest] {
            *weight += NEAR;
        }
        if self.settings.header.motion.from_references {
            self.scan_paths();
        }
        if let Some(column) = self.column.checked_sub(1) {
            self.scan_point(column);
        }
        self.scan_row(3);
        self.scan_column(3);
        if block.down > 0 {
            self.scan_row(5);
        }
        if block.across > 0 {
            self.scan_column(5);
        }
        self.stack.sort(0, nearest);
        self.stack.sort(nearest, self.stack.count);
        if self.stack.count < 2 {
            self.scan_others();
        }
        self.clamp();
        let all = self.matches.count();
        let new = usize::from(new);
        let contexts = &mut self.stack.contexts;
        (contexts.new, contexts.near) = match near.count() {
            0 => (all.min(1), all),
            1 => (3 - new, 2 + all),
            _ => (5 - new, 5),
        };
    }

    /// Whether a place is in the tile.
    fn is_inside(&self, column: usize, row: usize) -> bool {
        (self.columns[0]..self.columns[1]).contains(&column)
            && (self.rows[0]..self.rows[1]).contains(&row)
    }

    fn cell(&self, column: usize, row: usize) -> Option<&'a Cell> {
        let cells = self.cells;
        let is_inside = self.is_inside(column, row);
        is_inside.then(|| cells.known(column, row)).flatten()
    }

    /// Looks at the blocks `by` units above.
    fn scan_row(&mut self, by: usize) {
        let size = self.block.columns();
        let end = size.min(self.settings.columns - self.column).min(16);
        let far = by > 1;
        let by = if far { by - self.row % 2 } else { by };
        let Some(row) = self.row.checked_sub(by) else {
            return;
        };
        let first = self.column + usize::from(far && self.column.is_multiple_of(2));
        let mut at = 0;
        while at < end
            && let Some(cell) = self.cell(first + at, row)
        {
            let len = seen(size, cell.block.columns(), far);
            self.matches.above |= self.add(cell, 2 * len as u16);
            at += len;
        }
    }

    /// Looks at the blocks `by` units to the left.
    fn scan_column(&mut self, by: usize) {
        let size = self.block.rows();
        let end = size.min(self.settings.rows - self.row).min(16);
        let far = by > 1;
        let by = if far { by - self.column % 2 } else { by };
        let Some(column) = self.column.checked_sub(by) else {
            return;
        };
        let first = self.row + usize::from(far && self.row.is_multiple_of(2));
        let mut at = 0;
        while at < end
            && let Some(cell) = self.cell(column, first + at)
        {
            let len = seen(size, cell.block.rows(), far);
            self.matches.left |= self.add(cell, 2 * len as u16);
            at += len;
        }
    }

    /// Looks at a block in the row above.
    fn scan_point(&mut self, column: usize) {
        let row = self.row.checked_sub(1);
        let cell = row.and_then(|row| self.cell(column, row));
        if let Some(cell) = cell {
            self.matches.above |= self.add(cell, 4);
        }
    }

    /// Adds the vectors of a block that has the same references. Tells whether it has.
    fn add(&mut self, cell: &Cell, weight: u16) -> bool {
        if !cell.copied {
            return false;
        }
        let motion = &self.settings.header.motion;
        let mut found = false;
        if self.has_two() {
            if cell.references == self.references {
                let pair = [0, 1].map(|at| self.as_global(cell, at).unwrap_or(cell.vectors[at]));
                self.stack
                    .add(pair.map(|vector| vector.lowered(motion)), weight);
                found = true;
            }
        } else {
            for (reference, vector) in cell.references.into_iter().zip(cell.vectors) {
                if reference == self.references[0] {
                    let large = cell.block.across > 0 && cell.block.down > 0;
                    let global = self.as_global(cell, 0).filter(|_| large);
                    let vector = global.unwrap_or(vector).lowered(motion);
                    self.stack.add([vector, Vector::default()], weight);
                    found = true;
                }
            }
        }
        self.new |= found && cell.new;
        found
    }

    /// The vector of the frame, where a block moves with it by more than a vector tells.
    fn as_global(&self, cell: &Cell, at: usize) -> Option<Vector> {
        let reference = usize::try_from(self.references[at]).unwrap_or(0);
        let global = &self.settings.header.global[reference & 7];
        (cell.global && global.motion > Motion::Translation).then_some(self.stack.global[at])
    }

    /// Looks at the vectors of the references that go through the block.
    fn scan_paths(&mut self) {
        let (columns, rows) = (self.block.columns(), self.block.rows());
        let step = |units: usize| if units >= 16 { 4 } else { 2 };
        for down in (0..rows.min(16)).step_by(step(rows)) {
            for across in (0..columns.min(16)).step_by(step(columns)) {
                self.add_path(down, across);
            }
        }
        if (2..16).contains(&rows) && (2..16).contains(&columns) {
            // around it, in the same 64 by 64 samples
            let (row, column) = (self.row & 15, self.column & 15);
            if row + rows < 16 && column >= 2 {
                self.add_path_at(self.row + rows, self.column - 2);
            }
            if row + rows < 16 && column + columns < 16 {
                self.add_path_at(self.row + rows, self.column + columns);
            }
            if column + columns < 16 {
                self.add_path_at(self.row + rows - 2, self.column + columns);
            }
        }
    }

    fn add_path(&mut self, down: usize, across: usize) {
        let pair = self.add_path_at(self.row + down, self.column + across);
        if down == 0 && across == 0 {
            let global = self.stack.global;
            let far = |a: i16, b: i16| (i32::from(a) - i32::from(b)).abs() >= 16;
            let differs = pair.is_none_or(|pair| {
                let mut both = pair.iter().zip(&global);
                both.any(|(a, b)| far(a.down, b.down) || far(a.across, b.across))
            });
            self.stack.contexts.global = usize::from(differs);
        }
    }

    /// Adds the vectors through a place, and gives them.
    fn add_path_at(&mut self, row: usize, column: usize) -> Option<Pair> {
        let (row, column) = (row | 1, column | 1);
        if !self.is_inside(column, row) {
            return None;
        }
        let settings = self.settings;
        let path = settings.field.as_ref()?.at(column / 2, row / 2);
        let mut pair = Pair::default();
        let references = self.references.into_iter().zip(self.since);
        for (vector, (reference, frames)) in pair.iter_mut().zip(references) {
            if reference > 0 {
                *vector = path.over(frames)?.lowered(&settings.header.motion);
            }
        }
        self.stack.add(pair, 2);
        Some(pair)
    }

    /// Looks at the vectors of other references when there were not enough, then at that of the
    /// frame.
    fn scan_others(&mut self) {
        let mut others = Others::default();
        let columns = self
            .block
            .columns()
            .min(self.settings.columns - self.column);
        let rows = self.block.rows().min(self.settings.rows - self.row);
        let end = columns.min(rows).min(16);
        for above in [true, false] {
            let mut at = 0;
            while at < end && self.stack.count < 2 {
                let place = if above {
                    (Some(self.column + at), self.row.checked_sub(1))
                } else {
                    (self.column.checked_sub(1), Some(self.row + at))
                };
                let (Some(column), Some(row)) = place else {
                    break;
                };
                let Some(cell) = self.cell(column, row) else {
                    break;
                };
                self.add_other(cell, &mut others);
                at += if above {
                    cell.block.columns()
                } else {
                    cell.block.rows()
                };
            }
        }
        let global = self.stack.global;
        if !self.has_two() {
            for pair in &mut self.stack.pairs[self.stack.count.min(2)..2] {
                *pair = global;
            }
            return;
        }
        let combined = others.combined(global);
        if self.stack.count == 1 {
            let other = usize::from(combined[0] == self.stack.pairs[0]);
            self.push(combined[other]);
        } else {
            self.push(combined[0]);
            self.push(combined[1]);
        }
    }

    /// Adds a pair even if it is there.
    fn push(&mut self, pair: Pair) {
        let at = self.stack.count;
        self.stack.pairs[at] = pair;
        self.stack.weights[at] = 2;
        self.stack.count += 1;
    }

    fn add_other(&mut self, cell: &Cell, others: &mut Others) {
        let later = |reference: i8| self.settings.is_later(reference);
        for (reference, vector) in cell.references.into_iter().zip(cell.vectors) {
            if reference <= 0 {
                continue;
            }
            // the other way when only one of the two is shown later
            let turned = |own: i8| {
                if later(reference) == later(own) {
                    vector
                } else {
                    vector.opposite()
                }
            };
            if self.has_two() {
                for (at, &own) in self.references.iter().enumerate() {
                    if reference == own && others.same[at].count < 2 {
                        others.same[at].add(vector);
                    } else {
                        others.different[at].add(turned(own));
                    }
                }
            } else {
                let pair = [turned(self.references[0]), Vector::default()];
                if !self.stack.pairs[..self.stack.count].contains(&pair) {
                    self.push(pair);
                }
            }
        }
    }

    /// Keeps the vectors from pointing far out of the frame.
    fn clamp(&mut self) {
        /// Beside the block's size.
        const BORDER: i32 = 128;
        let near = |value: i16, at: usize, size: usize, whole: usize| {
            let border = BORDER + 32 * size as i32;
            let least = -32 * at as i32 - border;
            let most = 32 * (whole as i32 - size as i32 - at as i32) + border;
            // the end first, as the start is never above it
            i32::from(value).min(most).max(least)
        };
        let (block, settings) = (self.block, self.settings);
        for vector in self.stack.pairs[..self.stack.count].iter_mut().flatten() {
            *vector = Vector::new(
                near(vector.down, self.row, block.rows(), settings.rows),
                near(
                    vector.across,
                    self.column,
                    block.columns(),
                    settings.columns,
                ),
            );
        }
    }
}

/// Up to two vectors.
#[derive(Clone, Copy, Default)]
struct Two {
    vectors: [Vector; 2],
    count: usize,
}

impl Two {
    fn add(&mut self, vector: Vector) {
        if let Some(place) = self.vectors.get_mut(self.count) {
            *place = vector;
            self.count += 1;
        }
    }
}

/// Vectors of blocks that have only one of the references, or neither.
#[derive(Clone, Copy, Default)]
struct Others {
    same: [Two; 2],
    different: [Two; 2],
}

impl Others {
    fn combined(mut self, global: Pair) -> [Pair; 2] {
        for at in 0..2 {
            let different = self.different[at];
            for &vector in &different.vectors[..different.count] {
                self.same[at].add(vector);
            }
            self.same[at].add(global[at]);
            self.same[at].add(global[at]);
        }
        let [first, second] = self.same.map(|two| two.vectors);
        [[first[0], second[0]], [first[1], second[1]]]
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

/// How far a sample of luma moves with the frame.
fn moved(global: &Global, (x, y): (i32, i32), precise: bool) -> Vector {
    const ONE: i32 = 1 << PRECISION;
    let [down, across, ..] = global.matrix;
    match global.motion {
        Motion::None => Vector::default(),
        Motion::Translation => Vector::new(down >> (PRECISION - 3), across >> (PRECISION - 3)),
        _ => {
            let [first, second, a, b, c, d] = global.matrix;
            // in range, as places are up to 65536 and the others up to 8192
            let across = (a - ONE)
                .wrapping_mul(x)
                .wrapping_add(b.wrapping_mul(y))
                .wrapping_add(first);
            let down = c
                .wrapping_mul(x)
                .wrapping_add((d - ONE).wrapping_mul(y))
                .wrapping_add(second);
            let near = |way: i32| {
                if precise {
                    signed_round(way, PRECISION - 3)
                } else {
                    2 * signed_round(way, PRECISION - 2)
                }
            };
            Vector::new(near(down), near(across))
        }
    }
}
