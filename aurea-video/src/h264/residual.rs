//! Reads the coefficients of a macroblock (7.3.5.3 of the specification).

use super::cell::Kind;
use super::coder::{Block, Coder, Of};
use super::levels::Levels;
use super::macroblock::{Reader, place};
use super::tables::scans::{FIELD_4, FIELD_8, FRAME_4, FRAME_8};
use crate::Error;
use crate::common::layout::Chroma;

/// How coefficients are scaled.
#[derive(Clone, Copy)]
struct Scale<'a> {
    by: &'a [i32],
    sixths: u32,
    /// Bits of the factors after the point.
    point: u32,
    /// Whether they stay as they are.
    is_lossless: bool,
}

impl Scale<'_> {
    #[inline(always)]
    fn of(self, place: usize, value: i32) -> i32 {
        if self.is_lossless {
            return value;
        }
        let value = value.wrapping_mul(self.by[place]);
        shifted(value, self.sixths, self.point)
    }
}

/// `value` with `sixths` bits more and `point` fewer, rounded.
#[inline(always)]
fn shifted(value: i32, sixths: u32, point: u32) -> i32 {
    if sixths >= point {
        value << (sixths - point)
    } else {
        value.wrapping_add(1 << (point - sixths - 1)) >> (point - sixths)
    }
}

impl<'a, C: Coder> Reader<'a, C> {
    /// Reads the quantizer and all coefficients.
    pub(super) fn residual(&mut self) -> Result<(), Error> {
        self.read_quantizer()?;
        let more = 6 * (i32::from(self.slice.sequence.depth) - 8);
        self.cell.is_lossless = self.slice.sequence.lossless && self.quantizer + more == 0;
        if self.cell.coded == 0 && self.cell.kind != Kind::Whole {
            return Ok(());
        }
        let chroma = self.slice.sequence.chroma;
        let planes = if chroma == Chroma::Whole { 3 } else { 1 };
        for plane in 0..planes {
            if self.cell.kind == Kind::Whole {
                self.whole_plane(plane)?;
            } else {
                self.plane(plane)?;
            }
        }
        if chroma.is_apart() {
            self.chroma()?;
        }
        Ok(())
    }

    fn scale(&self, plane: usize, is_large: bool) -> Scale<'a> {
        let slice = self.slice;
        let depth = if plane == 0 {
            slice.sequence.depth
        } else {
            slice.sequence.chroma_depth
        };
        let quantizer = i32::from(slice.quantizers(self.quantizer)[plane]);
        let quantizer = (quantizer + 6 * (i32::from(depth) - 8)) as usize;
        let list = plane + if self.cell.is_intra() { 0 } else { 3 };
        let (by, point): (&[i32], u32) = if is_large {
            (&slice.scales.large[list][quantizer % 6], 6)
        } else {
            (&slice.scales.small[list][quantizer % 6], 4)
        };
        Scale {
            by,
            sixths: (quantizer / 6) as u32,
            point,
            is_lossless: self.cell.is_lossless,
        }
    }

    const fn scan(&self) -> &'static [u8; 16] {
        if self.cell.is_field {
            &FIELD_4
        } else {
            &FRAME_4
        }
    }

    /// What the blocks at the left and above have.
    fn beside_block(
        &self,
        plane: usize,
        column: usize,
        row: usize,
        last: usize,
    ) -> [Option<u8>; 2] {
        let counts = &self.cell.counts[plane];
        let cells = &self.out.cells;
        let left = if column > 0 {
            Some(counts[4 * row + column - 1])
        } else {
            // chroma of 4:2:0 has half the rows
            let half = usize::from(plane > 0 && self.slice.sequence.chroma == Chroma::Quarter);
            self.near.left.map(|left| {
                let (cell, row) = left.spot(row << half);
                cells[cell].counts[plane][4 * (row >> half) + last]
            })
        };
        let top = if row > 0 {
            Some(counts[4 * row + column - 4])
        } else {
            let rows = match self.slice.sequence.chroma {
                Chroma::Quarter if plane > 0 => 2,
                _ => 4,
            };
            let from = 4 * (rows - 1) + column;
            self.near.top.map(|top| cells[top].counts[plane][from])
        };
        [left, top]
    }

    /// What [`Block::beside`] is for blocks beside one that have so many coefficients.
    fn told(&self, [left, top]: [Option<u8>; 2]) -> usize {
        if C::IS_ARITHMETIC {
            let has = |count: Option<u8>| {
                usize::from(count.map_or(self.cell.is_intra(), |count| count > 0))
            };
            return has(left) + 2 * has(top);
        }
        match (left, top) {
            (Some(left), Some(top)) => usize::from((left + top + 1) >> 1),
            (Some(one), None) | (None, Some(one)) => one.into(),
            (None, None) => 0,
        }
    }

    /// The same for the DC coefficients of a plane.
    fn told_flat(&self, plane: usize) -> usize {
        let of = |cell: Option<usize>| cell.map(|cell| self.out.cells[cell].flat >> plane & 1);
        let near = &self.near;
        self.told([of(near.left.map(|left| left.cell())), of(near.top)])
    }

    /// A macroblock with DC coefficients of their own.
    fn whole_plane(&mut self, plane: usize) -> Result<(), Error> {
        let beside = if C::IS_ARITHMETIC {
            self.told_flat(plane)
        } else {
            self.told(self.beside_block(plane, 0, 0, 3))
        };
        let block = Block {
            of: Of::Flat,
            plane,
            most: 16,
            beside,
        };
        self.coder.levels(block, &mut self.levels)?;
        let scale = self.scale(plane, false);
        let scan = self.scan();
        let mut flat = [0; 16];
        if self.levels.len() > 0 {
            self.cell.flat |= 1 << plane;
            for (at, value) in self.levels.iter() {
                flat[usize::from(scan[at])] = value;
            }
            if !self.cell.is_lossless {
                spread(&mut flat);
                for value in &mut flat {
                    *value = shifted(value.wrapping_mul(scale.by[0]), scale.sixths, 6);
                }
            }
        }
        let has_rest = self.cell.coded & 15 != 0;
        for number in 0..16 {
            let (column, row) = place(number);
            self.out.queue.begin(16 * plane + number);
            let value = flat[4 * row + column];
            if value != 0 {
                self.out.queue.push(0, value);
            }
            if has_rest {
                let beside = self.told(self.beside_block(plane, column, row, 3));
                let block = Block {
                    of: Of::Rest,
                    plane,
                    most: 15,
                    beside,
                };
                self.coder.levels(block, &mut self.levels)?;
                self.cell.counts[plane][4 * row + column] = self.levels.len() as u8;
                self.keep(scale, &scan[1..]);
            }
            self.out.queue.end();
        }
        Ok(())
    }

    /// Hands the coefficients on.
    fn keep(&mut self, scale: Scale<'_>, scan: &[u8]) {
        for (at, value) in self.levels.iter() {
            let place = usize::from(scan[at]);
            self.out.queue.push(place, scale.of(place, value));
        }
    }

    fn plane(&mut self, plane: usize) -> Result<(), Error> {
        let is_large = self.cell.is_large;
        let scale = self.scale(plane, is_large);
        let coded = self.cell.coded;
        for part in (0..4).filter(|part| coded >> part & 1 == 1) {
            if is_large {
                self.large(plane, part, scale)?;
                continue;
            }
            for number in 4 * part..4 * part + 4 {
                let (column, row) = place(number);
                let block = Block {
                    of: Of::Small,
                    plane,
                    most: 16,
                    beside: self.told(self.beside_block(plane, column, row, 3)),
                };
                self.coder.levels(block, &mut self.levels)?;
                if self.levels.len() > 0 {
                    self.cell.counts[plane][4 * row + column] = self.levels.len() as u8;
                    self.out.queue.begin(16 * plane + number);
                    self.keep(scale, self.scan());
                    self.out.queue.end();
                }
            }
        }
        Ok(())
    }

    /// Coefficients of 8 by 8 samples.
    fn large(&mut self, plane: usize, part: usize, scale: Scale<'_>) -> Result<(), Error> {
        let scan = if self.cell.is_field {
            &FIELD_8
        } else {
            &FRAME_8
        };
        self.out.queue.begin(16 * plane + 4 * part);
        let (column, row) = place(4 * part);
        if C::IS_ARITHMETIC {
            let beside = if self.slice.sequence.chroma == Chroma::Whole {
                self.told(self.beside_large(plane, column, row))
            } else {
                // there are some
                usize::MAX
            };
            let block = Block {
                of: Of::Large,
                plane,
                most: 64,
                beside,
            };
            self.coder.levels(block, &mut self.levels)?;
            let count = self.levels.len() as u8;
            for at in [0, 1, 4, 5] {
                self.cell.counts[plane][4 * row + column + at] = count;
            }
            self.keep(scale, scan);
        } else {
            for turn in 0..4 {
                let (across, down) = place(turn);
                let (column, row) = (column + across, row + down);
                let block = Block {
                    of: Of::Small,
                    plane,
                    most: 16,
                    beside: self.told(self.beside_block(plane, column, row, 3)),
                };
                self.coder.levels(block, &mut self.levels)?;
                self.cell.counts[plane][4 * row + column] = self.levels.len() as u8;
                // each has every fourth one
                for (at, value) in self.levels.iter() {
                    let place = usize::from(scan[4 * at + turn]);
                    self.out.queue.push(place, scale.of(place, value));
                }
            }
        }
        self.out.queue.end();
        Ok(())
    }

    /// What the 8 by 8 beside one have. Those of 4 by 4 have none.
    fn beside_large(&self, plane: usize, column: usize, row: usize) -> [Option<u8>; 2] {
        let [left, top] = self.beside_block(plane, column, row, 3);
        let is_none = |cell: usize| {
            let cell = &self.out.cells[cell];
            !cell.is_large && cell.kind != Kind::Raw
        };
        let is_left_none =
            column == 0 && self.near.left.is_some_and(|left| is_none(left.spot(row).0));
        let is_top_none = row == 0 && self.near.top.is_some_and(is_none);
        [
            if is_left_none { Some(0) } else { left },
            if is_top_none { Some(0) } else { top },
        ]
    }

    fn chroma(&mut self) -> Result<(), Error> {
        let coded = self.cell.coded_chroma();
        if coded == 0 {
            return Ok(());
        }
        let rows = if self.slice.sequence.chroma == Chroma::Half {
            4
        } else {
            2
        };
        let mut flat = [[0; 8]; 2];
        for (plane, flat) in (1..3).zip(&mut flat) {
            let block = Block {
                of: Of::ChromaFlat,
                plane: 0,
                most: 2 * rows,
                beside: if C::IS_ARITHMETIC {
                    self.told_flat(plane)
                } else {
                    0
                },
            };
            self.coder.levels(block, &mut self.levels)?;
            if self.levels.len() > 0 {
                self.cell.flat |= 1 << plane;
                let scale = self.scale(plane, false);
                *flat = chroma_flat(&self.levels, scale, rows, self.flat_scale(plane));
            }
        }
        for plane in 1..3 {
            let scale = self.scale(plane, false);
            for (number, &value) in flat[plane - 1][..2 * rows].iter().enumerate() {
                let (column, row) = (number % 2, number / 2);
                self.out.queue.begin(16 * plane + number);
                if value != 0 {
                    self.out.queue.push(0, value);
                }
                if coded == 2 {
                    let block = Block {
                        of: Of::ChromaRest,
                        plane: 0,
                        most: 15,
                        beside: self.told(self.beside_block(plane, column, row, 1)),
                    };
                    self.coder.levels(block, &mut self.levels)?;
                    self.cell.counts[plane][4 * row + column] = self.levels.len() as u8;
                    let scan = self.scan();
                    self.keep(scale, &scan[1..]);
                }
                self.out.queue.end();
            }
        }
        Ok(())
    }

    /// The factor of DC coefficients of 4:2:2, whose quantizer is 3 higher, and its sixths.
    fn flat_scale(&self, plane: usize) -> (i32, u32) {
        let slice = self.slice;
        let quantizer = i32::from(slice.quantizers(self.quantizer)[plane]);
        let depth = i32::from(slice.sequence.chroma_depth);
        let quantizer = (quantizer + 6 * (depth - 8) + 3) as usize;
        let list = plane + if self.cell.is_intra() { 0 } else { 3 };
        (
            slice.scales.small[list][quantizer % 6][0],
            (quantizer / 6) as u32,
        )
    }
}

/// The DC coefficients of chroma blocks (8.5.11).
fn chroma_flat(levels: &Levels, scale: Scale<'_>, rows: usize, tall: (i32, u32)) -> [i32; 8] {
    /// Where those of 4:2:2 are, row by row.
    const TALL: [usize; 8] = [0, 2, 1, 4, 6, 3, 5, 7];
    let mut flat = [0; 8];
    for (at, value) in levels.iter() {
        flat[if rows == 4 { TALL[at] } else { at }] = value;
    }
    if scale.is_lossless {
        return flat;
    }
    let mut out = [0; 8];
    for column in 0..2 {
        let turned = if column == 0 {
            i32::wrapping_add
        } else {
            i32::wrapping_sub
        };
        let row = |row: usize| turned(flat[2 * row], flat[2 * row + 1]);
        if rows == 2 {
            let [a, b] = [row(0), row(1)];
            for (at, value) in [a.wrapping_add(b), a.wrapping_sub(b)]
                .into_iter()
                .enumerate()
            {
                let value = value.wrapping_mul(scale.by[0]) << scale.sixths;
                out[2 * at + column] = value >> 5;
            }
        } else {
            let values = spread_4([0, 1, 2, 3].map(row));
            for (at, value) in values.into_iter().enumerate() {
                out[2 * at + column] = shifted(value.wrapping_mul(tall.0), tall.1, 6);
            }
        }
    }
    out
}

/// The transform of DC coefficients (8.5.10).
fn spread(flat: &mut [i32; 16]) {
    for row in flat.as_chunks_mut::<4>().0 {
        *row = spread_4(*row);
    }
    for column in 0..4 {
        let values = spread_4([0, 1, 2, 3].map(|row| flat[4 * row + column]));
        for (row, value) in values.into_iter().enumerate() {
            flat[4 * row + column] = value;
        }
    }
}

fn spread_4([a, b, c, d]: [i32; 4]) -> [i32; 4] {
    let (sum, difference) = (a.wrapping_add(b), a.wrapping_sub(b));
    let (other_sum, other_difference) = (c.wrapping_add(d), c.wrapping_sub(d));
    [
        sum.wrapping_add(other_sum),
        sum.wrapping_sub(other_sum),
        difference.wrapping_sub(other_difference),
        difference.wrapping_add(other_difference),
    ]
}
