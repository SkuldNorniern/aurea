//! Blocks that turn and stretch as the ones around them (7.10.3, 7.10.4 and 7.11.3.5 to 7.11.3.8 of
//! the specification).

use super::super::block::Current;
use super::super::frame::Cell;
use super::super::header::PRECISION;
use super::super::tile::Tile;
use super::vector::Vector;

/// How the place of a sample turns into that in a reference, as in a
/// [`Global`](super::super::header::Global).
pub(super) type Matrix = [i32; 6];

const ONE: i32 = 1 << PRECISION;

/// Most blocks around one that are looked at.
const MOST: usize = 8;

/// Where the middles of the blocks around one went, in eighths of a sample from the middle of that
/// one: across and down, before and after.
#[derive(Default)]
pub(super) struct Paths {
    all: [[i32; 4]; MOST],
    seen: usize,
    used: usize,
}

impl Paths {
    pub(super) fn is_empty(&self) -> bool {
        self.seen == 0
    }

    fn add(&mut self, path: [i32; 4], far: bool) {
        self.seen += 1;
        // the first one is there until there is a better one
        if self.seen > 1 && far {
            return;
        }
        self.all[self.used] = path;
        self.used += usize::from(!far);
    }

    /// The matrix that suits the paths best, `None` when there is none a block may have.
    pub(super) fn matrix(&self, current: &Current) -> Option<Matrix> {
        /// Paths that are longer do not count.
        const LONGEST: i32 = 256;
        let vector = current.inter.vectors[0];
        let (down, across) = (i32::from(vector.down), i32::from(vector.across));
        // sums of products, symmetric: across by across, across by down, down by down
        let mut own = [0_i32; 3];
        let mut other = [[0_i32; 2]; 2];
        for &[x, y, to_x, to_y] in &self.all[..self.used.max(1)] {
            let (to_x, to_y) = (to_x - across, to_y - down);
            if (x - to_x).abs() >= LONGEST || (y - to_y).abs() >= LONGEST {
                continue;
            }
            let product = |a: i32, b: i32| ((a * b) >> 2) + a + b;
            own[0] += product(x, x) + 8;
            own[1] += product(x, y) + 4;
            own[2] += product(y, y) + 8;
            other[0][0] += product(x, to_x) + 8;
            other[0][1] += product(y, to_x) + 4;
            other[1][0] += product(x, to_y) + 4;
            other[1][1] += product(y, to_y) + 8;
        }
        let [xx, xy, yy] = own.map(i64::from);
        let (factor, shift) = inverse(xx * yy - xy * xy)?;
        let shift = shift - PRECISION.cast_signed();
        let (factor, shift) = if shift < 0 {
            (factor << -shift, 0)
        } else {
            (factor, shift)
        };
        let part = |value: i64, base: i32| {
            const FARTHEST: i32 = 1 << 13;
            let value = signed_round(i128::from(value) * i128::from(factor), shift);
            value.clamp((base - FARTHEST + 1).into(), (base + FARTHEST - 1).into()) as i32
        };
        let [[ax, ay], [bx, by]] = other.map(|other| other.map(i64::from));
        let a = part(yy * ax - xy * ay, ONE);
        let b = part(xx * ay - xy * ax, 0);
        let c = part(yy * bx - xy * by, 0);
        let d = part(xx * by - xy * bx, ONE);
        let [x, y] = middle(current).map(i64::from);
        let start = |way: i32, by_x: i32, by_y: i32| {
            const FARTHEST: i64 = 1 << 23;
            let moved = i64::from(way) << (PRECISION - 3);
            let start = moved - (x * i64::from(by_x) + y * i64::from(by_y));
            start.clamp(-FARTHEST, FARTHEST - 1) as i32
        };
        let first = start(across, a - ONE, b);
        let second = start(down, c, d - ONE);
        let matrix = [first, second, a, b, c, d];
        Shear::new(&matrix).map(|_| matrix)
    }
}

/// The sample in the middle of a block, across and down.
fn middle(current: &Current) -> [i32; 2] {
    let block = current.block;
    [
        (4 * current.column + 2 * block.columns()) as i32 - 1,
        (4 * current.row + 2 * block.rows()) as i32 - 1,
    ]
}

/// What to multiply with, and by how much to shift after it, instead of dividing by a number.
/// `None` for 0.
fn inverse(value: i64) -> Option<(i64, i32)> {
    /// Bits that the factor follows, below the highest one.
    const BITS: u32 = 8;
    const PRECISION: i32 = 14;
    let size = value.unsigned_abs();
    let highest = size.checked_ilog2()?;
    let rest = size - (1 << highest);
    let place = if highest > BITS {
        let shift = highest - BITS;
        (rest + (1 << (shift - 1))) >> shift
    } else {
        rest << (BITS - highest)
    } as i64;
    let all = (1 << BITS) + place;
    let factor = ((1 << (PRECISION + 8)) + all / 2) / all;
    Some((factor * value.signum(), highest as i32 + PRECISION))
}

/// `value` over a power of two, halves away from 0.
fn signed_round(value: i128, shift: i32) -> i128 {
    let half = (1_i128 << shift) >> 1;
    value.signum() * ((value.abs() + half) >> shift)
}

/// A matrix as two passes, each along rows or columns: how much the places of samples change with
/// those across and down.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shear {
    pub(super) rows: [i32; 2],
    pub(super) columns: [i32; 2],
}

impl Shear {
    /// `None` when the passes would go too far.
    pub(super) fn new(matrix: &Matrix) -> Option<Self> {
        let [_, _, a, b, c, d] = *matrix;
        let reduce = |value: i64| {
            const BITS: u32 = 6;
            let value = value.clamp(i16::MIN.into(), i16::MAX.into()) as i32;
            value.signum() * ((value.abs() + (1 << (BITS - 1))) >> BITS << BITS)
        };
        let (factor, shift) = inverse(a.into()).filter(|_| a > 0)?;
        let over = |value: i64| signed_round(i128::from(value) * i128::from(factor), shift) as i64;
        let shear = Self {
            rows: [reduce(i64::from(a) - i64::from(ONE)), reduce(b.into())],
            columns: [
                reduce(over(i64::from(c) << PRECISION)),
                reduce(i64::from(d) - over(i64::from(b) * i64::from(c)) - i64::from(ONE)),
            ],
        };
        let [[a, b], [c, d]] = [shear.rows, shear.columns].map(|pass| pass.map(i32::abs));
        (4 * a + 7 * b < ONE && 4 * c + 4 * d < ONE).then_some(shear)
    }
}

impl Tile<'_> {
    /// Whether a block above or at the left is predicted from another frame.
    pub(super) fn has_moving_neighbour(&self, current: &Current) -> bool {
        let cells = &self.frame.cells;
        let (column, row, block) = (current.column, current.row, current.block);
        let moves = |column: usize, row: usize| cells.at(column, row).references[0] > 0;
        let across = (column + block.columns()).min(self.settings.columns);
        let down = (row + block.rows()).min(self.settings.rows);
        (current.above[0]
            && (column..across)
                .step_by(2)
                .any(|column| moves(column | 1, row - 1)))
            || (current.left[0] && (row..down).step_by(2).any(|row| moves(column - 1, row | 1)))
    }

    /// The paths of the blocks around one that have the same reference.
    pub(super) fn paths_around(&self, current: &Current) -> Paths {
        let mut paths = Paths::default();
        let (column, row, block) = (current.column, current.row, current.block);
        let (columns, rows) = (block.columns(), block.rows());
        let cells = &self.frame.cells;
        let mut corners = [true; 2];
        if current.above[0] {
            let width = cells.at(column, row - 1).block.columns();
            if columns <= width {
                let before = column & (width - 1);
                corners = [before == 0, width - before <= columns];
            }
            let end = columns.min(self.settings.columns - column);
            let mut at = 0;
            while at < end {
                let cell = self.add_path(current, &mut paths, column + at, row - 1);
                at += columns.min(cell.map_or(1, |cell| cell.block.columns()));
            }
        }
        if current.left[0] {
            let height = cells.at(column - 1, row).block.rows();
            if rows <= height {
                corners[0] &= row & (height - 1) == 0;
            }
            let end = rows.min(self.settings.rows - row);
            let mut at = 0;
            while at < end {
                let cell = self.add_path(current, &mut paths, column - 1, row + at);
                at += rows.min(cell.map_or(1, |cell| cell.block.rows()));
            }
        }
        if corners[0] && current.above[0] && current.left[0] {
            self.add_path(current, &mut paths, column - 1, row - 1);
        }
        if corners[1] && block.longest() <= 4 && current.above[0] {
            self.add_path(current, &mut paths, column + columns, row - 1);
        }
        paths
    }

    /// Adds the path of the block at a place, which it gives.
    fn add_path(
        &self,
        current: &Current,
        paths: &mut Paths,
        column: usize,
        row: usize,
    ) -> Option<&Cell> {
        if !self.is_inside(column, row) {
            return None;
        }
        let cell = self.frame.cells.at(column, row);
        let same = cell.known && cell.references == [current.inter.references[0], -1];
        if !same || paths.seen >= MOST {
            return Some(cell);
        }
        let far = {
            let block = current.block;
            let most = (4 * block.columns().max(block.rows()) as i32).clamp(16, 112);
            let own = current.inter.vectors[0];
            let apart = |a: i16, b: i16| (i32::from(a) - i32::from(b)).abs();
            let Vector { down, across } = cell.vectors[0];
            apart(down, own.down) + apart(across, own.across) > most
        };
        let [own_x, own_y] = middle(current);
        let block = cell.block;
        let place = |at: usize, units: usize| ((at & !(units - 1)) * 4 + 2 * units) as i32 - 1;
        let x = 8 * (place(column, block.columns()) - own_x);
        let y = 8 * (place(row, block.rows()) - own_y);
        let vector = cell.vectors[0];
        paths.add(
            [
                x,
                y,
                x + i32::from(vector.across),
                y + i32::from(vector.down),
            ],
            far,
        );
        Some(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverses_divide() {
        for value in [1, 3, 255, 256, 65_537, 1 << 40, -77] {
            let (factor, shift) = inverse(value).unwrap();
            let one = value as f64 * factor as f64 / 2_f64.powi(shift);
            assert!((one - 1.0).abs() < 0.01, "{value}: {one}");
        }
        assert!(inverse(0).is_none());
    }

    #[test]
    fn a_matrix_that_turns_far_is_not_used() {
        assert!(Shear::new(&[5, 9, ONE, 0, 0, ONE]).is_some());
        assert!(Shear::new(&[0, 0, ONE, ONE / 2, -ONE / 2, ONE]).is_none());
        assert!(Shear::new(&[0, 0, -ONE, 0, 0, ONE]).is_none());
    }
}
