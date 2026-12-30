//! How far blocks moved: what is likely from the blocks around them, and what is told (6.4.19 and 6.5
//! of the specification).

use super::block::{Motion, Vector};
use super::chances::trees;
use super::mode::{Block, Reader};

/// Eighths of a sample across a cell.
const CELL: i32 = 64;
/// How far vectors lead out of the picture, at most, and those that others are told from.
const BORDER: i32 = 16 << 3;
const FAR_BORDER: i32 = (160 - 4) << 3;
/// From here on vectors have no eighths.
const LARGE: u16 = 8 << 3;

/// Rows and columns of the cells to look at, by the size of the block.
const PLACES: [[(i8, i8); 8]; 13] = [
    [
        (-1, 0),
        (0, -1),
        (-1, -1),
        (-2, 0),
        (0, -2),
        (-2, -1),
        (-1, -2),
        (-2, -2),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, -1),
        (-2, 0),
        (0, -2),
        (-2, -1),
        (-1, -2),
        (-2, -2),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, -1),
        (-2, 0),
        (0, -2),
        (-2, -1),
        (-1, -2),
        (-2, -2),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, -1),
        (-2, 0),
        (0, -2),
        (-2, -1),
        (-1, -2),
        (-2, -2),
    ],
    [
        (0, -1),
        (-1, 0),
        (1, -1),
        (-1, -1),
        (0, -2),
        (-2, 0),
        (-2, -1),
        (-1, -2),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, 1),
        (-1, -1),
        (-2, 0),
        (0, -2),
        (-1, -2),
        (-2, -1),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, 1),
        (1, -1),
        (-1, -1),
        (-3, 0),
        (0, -3),
        (-3, -3),
    ],
    [
        (0, -1),
        (-1, 0),
        (2, -1),
        (-1, -1),
        (-1, 1),
        (0, -3),
        (-3, 0),
        (-3, -3),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, 2),
        (-1, -1),
        (1, -1),
        (-3, 0),
        (0, -3),
        (-3, -3),
    ],
    [
        (-1, 1),
        (1, -1),
        (-1, 2),
        (2, -1),
        (-1, -1),
        (-3, 0),
        (0, -3),
        (-3, -3),
    ],
    [
        (0, -1),
        (-1, 0),
        (4, -1),
        (-1, 2),
        (-1, -1),
        (0, -3),
        (-3, 0),
        (2, -1),
    ],
    [
        (-1, 0),
        (0, -1),
        (-1, 4),
        (2, -1),
        (-1, -1),
        (-3, 0),
        (0, -3),
        (-1, 2),
    ],
    [
        (-1, 3),
        (3, -1),
        (-1, 4),
        (4, -1),
        (-1, -1),
        (-1, 0),
        (0, -1),
        (-1, 6),
    ],
];

/// The context of the mode, by what the two nearest blocks count for.
const CONTEXTS: [u8; 19] = [2, 3, 4, 1, 3, 0, 0, 0, 0, 5, 5, 0, 5, 0, 0, 0, 0, 0, 6];

/// What a block's mode counts for.
fn weight(mode: u8) -> usize {
    match mode {
        0..10 => 9,
        12 => 3,
        13 => 1,
        _ => 0,
    }
}

/// Up to two different vectors.
#[derive(Default)]
struct Found {
    vectors: [Vector; 2],
    count: usize,
}

impl Found {
    fn add(&mut self, vector: Vector) {
        if self.count == 0 || self.count == 1 && self.vectors[0] != vector {
            self.vectors[self.count] = vector;
            self.count += 1;
        }
    }

    fn is_full(&self) -> bool {
        self.count == 2
    }

    /// Adds the vector to the same reference.
    fn add_same(&mut self, motion: &Motion, reference: i8) {
        let pairs = motion.references.iter().zip(motion.vectors);
        if let Some((_, vector)) = pairs.into_iter().find(|pair| *pair.0 == reference) {
            self.add(vector);
        }
    }

    /// Adds the vectors to other references, turned where time runs the other way.
    fn add_other(&mut self, motion: &Motion, reference: i8, later: [bool; 4]) {
        let turned = |at: usize| {
            let vector = motion.vectors[at];
            let other = motion.references[at] as usize;
            if later[other] == later[reference as usize] {
                vector
            } else {
                Vector {
                    down: vector.down.wrapping_neg(),
                    across: vector.across.wrapping_neg(),
                }
            }
        };
        let is_other = |at: usize| motion.references[at] > 0 && motion.references[at] != reference;
        if is_other(0) {
            self.add(turned(0));
        }
        if is_other(1) && motion.vectors[0] != motion.vectors[1] {
            self.add(turned(1));
        }
    }
}

fn is_large(vector: Vector) -> bool {
    vector.down.unsigned_abs() >= LARGE || vector.across.unsigned_abs() >= LARGE
}

impl Reader<'_> {
    /// The vectors that blocks around `block` have for `reference`, and the context of its mode. For
    /// the 4 by 4 samples `part` of a small block they come from the closest ones.
    pub(super) fn candidates(
        &self,
        block: &Block,
        reference: i8,
        part: Option<usize>,
    ) -> ([Vector; 2], usize) {
        /// Which 4 by 4 samples of a block to the left or above are beside a part.
        const BESIDE: [[usize; 2]; 4] = [[1, 2], [1, 3], [3, 2], [3, 3]];
        let mut found = Found::default();
        let places = &PLACES[block.cell.size.index()];
        let mut seen = 0;
        for &(row, column) in &places[..2] {
            let Some((column_at, row_at)) = self.place(block, (row, column)) else {
                continue;
            };
            let cell = self.cells.at(column_at, row_at);
            seen += weight(cell.mode);
            let at = part.map_or(3, |part| BESIDE[part][usize::from(column == 0)]);
            let same = cell.references.iter().position(|&own| own == reference);
            if let Some(same) = same {
                found.add(cell.vectors[same][at]);
            }
        }
        self.look_further(block, reference, &mut found);
        let vectors = found
            .vectors
            .map(|vector| self.clamped(block, vector, BORDER));
        (vectors, usize::from(CONTEXTS[seen]))
    }

    fn look_further(&self, block: &Block, reference: i8, found: &mut Found) {
        let places = &PLACES[block.cell.size.index()];
        let motion = |&place: &(i8, i8)| {
            let (column, row) = self.place(block, place)?;
            let cell = self.cells.at(column, row);
            Some(Motion {
                references: cell.references,
                vectors: cell.vectors.map(|vectors| vectors[3]),
            })
        };
        let before = self.settings.motion;
        let before = before.map(|before| *before.at(block.column, block.row));
        let later = self.settings.header.later;
        for motion in places[2..].iter().filter_map(motion).chain(before) {
            if found.is_full() {
                return;
            }
            found.add_same(&motion, reference);
        }
        for motion in places.iter().filter_map(motion).chain(before) {
            if found.is_full() {
                return;
            }
            found.add_other(&motion, reference, later);
        }
    }

    /// The column and row of a cell near `block`, if it is in the tile's columns.
    #[inline(always)]
    fn place(&self, block: &Block, (row, column): (i8, i8)) -> Option<(usize, usize)> {
        let row = block.row.checked_add_signed(row.into())?;
        let column = block.column.checked_add_signed(column.into())?;
        let [first, end] = self.columns;
        let inside = row < self.settings.rows && column >= first && column < end;
        inside.then_some((column, row))
    }

    /// `vector`, no more than `border` out of the picture.
    fn clamped(&self, block: &Block, vector: Vector, border: i32) -> Vector {
        let (across, down) = block.cell.size.cells();
        let limit = |value: i16, at: usize, len: usize, end: usize| {
            let first = -(at as i32) * CELL - border;
            let last = (end as i32 - len as i32 - at as i32) * CELL + border;
            i32::from(value).clamp(first, last.max(first)) as i16
        };
        Vector {
            down: limit(vector.down, block.row, down, self.settings.rows),
            across: limit(vector.across, block.column, across, self.settings.columns),
        }
    }

    /// `vector` as others are told from it.
    pub(super) fn best(&self, block: &Block, vector: Vector) -> Vector {
        let mut vector = vector;
        if !self.settings.header.precise || is_large(vector) {
            // without the eighth, nearer to 0
            for way in [&mut vector.down, &mut vector.across] {
                *way -= way.signum() * (*way & 1);
            }
        }
        self.clamped(block, vector, FAR_BORDER)
    }

    /// The vectors that are likely for one of the parts of a small block.
    pub(super) fn candidates_of_part(&self, block: &Block, at: usize, part: usize) -> [Vector; 2] {
        let own = block.cell.vectors[at];
        let (around, _) = self.candidates(block, block.cell.references[at], Some(part));
        let before: &[Vector] = match part {
            0 => return around,
            1 | 2 => &[own[0]],
            _ => &[own[2], own[1], own[0]],
        };
        let mut found = Found::default();
        for &vector in before.iter().chain(&around) {
            found.add(vector);
        }
        found.vectors
    }

    /// `best` moved by what is told.
    pub(super) fn moved(&mut self, best: Vector) -> Vector {
        let precise = self.settings.header.precise && !is_large(best);
        let chances = &self.settings.chances.joint;
        let joint = self.bools.tree(&trees::FOUR, chances);
        self.counts.joint[usize::from(joint)] += 1;
        let mut vector = best;
        if joint >= 2 {
            vector.down = vector.down.wrapping_add(self.way(0, precise));
        }
        if joint & 1 == 1 {
            vector.across = vector.across.wrapping_add(self.way(1, precise));
        }
        vector
    }

    /// How far one direction moves.
    fn way(&mut self, way: usize, precise: bool) -> i16 {
        let bools = &mut self.bools;
        let chances = &self.settings.chances.moves[way];
        let counts = &mut self.counts.moves[way];
        let negative = bools.get(chances.sign);
        counts.sign[usize::from(negative)] += 1;
        let class = bools.tree(&trees::MOVE_CLASS, &chances.class);
        counts.class[usize::from(class)] += 1;
        let small = class == 0;
        let mut whole = 0_usize;
        if small {
            whole = usize::from(bools.get(chances.small));
            counts.small[whole] += 1;
        }
        for at in 0..usize::from(class) {
            let bit = usize::from(bools.get(chances.bits[at]));
            counts.bits[at][bit] += 1;
            whole |= bit << at;
        }
        let (quarters, quarter_counts) = if small {
            (
                &chances.small_quarter[whole],
                &mut counts.small_quarter[whole],
            )
        } else {
            (&chances.quarter, &mut counts.quarter)
        };
        let quarter = usize::from(bools.tree(&trees::FOUR, quarters));
        quarter_counts[quarter] += 1;
        let (eighth, eighth_counts) = if small {
            (chances.small_eighth, &mut counts.small_eighth)
        } else {
            (chances.eighth, &mut counts.eighth)
        };
        // counted even where it is not told
        let eighth = usize::from(!precise || bools.get(eighth));
        eighth_counts[eighth] += 1;
        let start = if small { 0 } else { 2 << (class + 2) };
        let size = (start + (whole << 3 | quarter << 1 | eighth) + 1) as i16;
        if negative { size.wrapping_neg() } else { size }
    }
}
