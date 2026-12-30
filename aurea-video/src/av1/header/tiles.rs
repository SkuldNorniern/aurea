//! Tiles of a frame (5.9.15).

use alloc::vec;
use alloc::vec::{IntoIter, Vec};

use crate::Error;
use crate::common::bits::Bits;
use crate::common::window::Window;

/// Most tiles across, and down.
const MOST: u32 = 64;
const MAX_WIDTH: u32 = 4096;
const MAX_AREA: u32 = 4096 * 2304;

/// How a frame is cut into tiles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Tiles {
    pub(in super::super) columns: Cuts,
    pub(in super::super) rows: Cuts,
    /// Bytes of a tile's size, 0 for a single tile.
    pub(in super::super) size_bytes: usize,
    /// The tile whose statistics later frames start from.
    pub(in super::super) kept: usize,
}

/// Cuts in one direction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Cuts {
    /// Where each tile starts and the last one ends, in units of 4 pixels.
    pub(in super::super) starts: Vec<u32>,
    /// Bits of a tile's number.
    bits: u32,
}

/// A direction of the frame.
#[derive(Clone, Copy)]
struct Side {
    /// In units of 4 pixels.
    units: u32,
    /// Units in a superblock, as a power of two.
    shift: u32,
}

impl Side {
    fn new(pixels: u32, large_blocks: bool) -> Self {
        Self {
            units: 2 * pixels.div_ceil(8),
            shift: if large_blocks { 5 } else { 4 },
        }
    }

    fn blocks(self) -> u32 {
        self.units.div_ceil(1 << self.shift)
    }

    /// Cuts at `blocks`, the last of them the end.
    fn cut(self, blocks: Vec<u32>, bits: u32) -> Result<Cuts, Error> {
        if blocks.len() > MOST as usize + 1 {
            return Err(Error::Damaged);
        }
        let units = blocks.into_iter();
        Ok(Cuts {
            starts: units.map(|at| (at << self.shift).min(self.units)).collect(),
            bits,
        })
    }

    /// Tiles of one size, at least 2 to the `least`.
    fn even(self, bits: &mut Bits<'_>, least: u32) -> Result<Cuts, Error> {
        let blocks = self.blocks();
        let most = log2(1, blocks.min(MOST));
        let mut count = least;
        while count < most && bits.flag()? {
            count += 1;
        }
        let size = blocks.div_ceil(1 << count);
        let starts = (0..blocks).step_by(size as usize);
        self.cut(starts.chain([blocks]).collect(), count)
    }

    /// Tiles that tell their sizes, each `most` blocks at most. Gives the largest too.
    fn told(self, bits: &mut Bits<'_>, most: u32) -> Result<(Cuts, u32), Error> {
        let (blocks, mut largest) = (self.blocks(), 0);
        let mut starts = vec![0];
        let mut at = 0;
        while at < blocks {
            let size = bits.below((blocks - at).min(most))? + 1;
            largest = largest.max(size);
            at += size;
            starts.push(at);
        }
        let count = (starts.len() - 1).next_power_of_two().ilog2();
        Ok((self.cut(starts, count)?, largest))
    }
}

impl Cuts {
    pub(in super::super) fn count(&self) -> usize {
        self.starts.len() - 1
    }

    /// Where the tiles start among values that are for as many samples each as 2 to the `shift`, then
    /// `end`.
    pub(in super::super) fn places(&self, shift: u8, end: usize) -> Vec<usize> {
        let starts = self.starts[..self.count()].iter();
        let places = starts.map(|&at| ((4 * at as usize) >> shift).min(end));
        places.chain([end]).collect()
    }

    /// Where the tile `at` starts and ends.
    pub(in super::super) fn span(&self, at: usize) -> [usize; 2] {
        [self.starts[at] as usize, self.starts[at + 1] as usize]
    }
}

impl Tiles {
    /// The part of each tile in `values`, a row of `stride` after the other. A value is for as many
    /// samples as a power of two tells, both ways. The last tiles have all that is over.
    pub(in super::super) fn windows<'a, T>(
        &self,
        values: &'a mut [T],
        stride: usize,
        shifts: (u8, u8),
    ) -> IntoIter<Window<'a, T>> {
        let height = values.len().checked_div(stride).unwrap_or(0);
        let columns = self.columns.places(shifts.0, stride);
        let rows = self.rows.places(shifts.1, height);
        Window::split(values, stride, &columns, &rows).into_iter()
    }

    pub(in super::super) fn count(&self) -> usize {
        self.columns.count() * self.rows.count()
    }

    /// Bits of a tile's number.
    pub(in super::super) fn bits(&self) -> u32 {
        self.columns.bits + self.rows.bits
    }

    pub(super) fn read(
        bits: &mut Bits<'_>,
        (width, height): (u32, u32),
        large_blocks: bool,
    ) -> Result<Self, Error> {
        let (across, down) = (
            Side::new(width, large_blocks),
            Side::new(height, large_blocks),
        );
        let block = across.shift + 2;
        let widest = MAX_WIDTH >> block;
        let area = across.blocks() * down.blocks();
        let least_columns = log2(widest, across.blocks());
        let least = least_columns.max(log2(MAX_AREA >> (2 * block), area));
        let (columns, rows) = if bits.flag()? {
            let columns = across.even(bits, least_columns)?;
            let rows = down.even(bits, least.saturating_sub(columns.bits))?;
            (columns, rows)
        } else {
            let (columns, largest) = across.told(bits, widest)?;
            let area = if least > 0 { area >> (least + 1) } else { area };
            let (rows, _) = down.told(bits, (area / largest).max(1))?;
            (columns, rows)
        };
        let mut tiles = Self {
            columns,
            rows,
            size_bytes: 0,
            kept: 0,
        };
        if tiles.bits() > 0 {
            tiles.kept = bits.bits(tiles.bits())? as usize;
            tiles.size_bytes = usize::from(bits.byte(2)?) + 1;
        }
        Ok(tiles)
    }
}

/// How often `size` is doubled to reach `target`.
fn log2(size: u32, target: u32) -> u32 {
    let mut count = 0;
    while size << count < target {
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_tiles_cover_the_frame() {
        // two columns of 1920x1080, one row
        let tiles = Tiles::read(&mut Bits::new(&[0b1100_0000, 0]), (1920, 1080), false).unwrap();
        assert_eq!(tiles.columns.starts, [0, 240, 480]);
        assert_eq!(tiles.rows.starts, [0, 270]);
        assert_eq!((tiles.count(), tiles.bits()), (2, 1));
    }

    #[test]
    fn told_tiles_cover_the_frame() {
        // 128 pixels: one block, then the other
        let tiles = Tiles::read(&mut Bits::new(&[0b0000_0000, 0]), (128, 64), false).unwrap();
        assert_eq!(tiles.columns.starts, [0, 16, 32]);
        assert_eq!(tiles.rows.starts, [0, 16]);
    }
}
