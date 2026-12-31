//! How coarse coefficients are (8.6.1 of the specification).

use super::reader::Reader;
use super::tables::CHROMA_QUANTIZERS;
use super::tables::contexts::{CHROMA_QUANTIZER, QUANTIZER};
use super::unit::Slice;
use crate::Error;
use crate::common::layout::Chroma;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Quantizers {
    /// The one of luma, of the unit that is read or the last one.
    pub(super) luma: i32,
    /// Whether it was told since the last group began.
    is_told: bool,
    /// Added to those of chroma.
    chroma: [i32; 2],
    is_chroma_told: bool,
}

impl Quantizers {
    /// Those that a slice starts with.
    pub(super) fn new(luma: i32) -> Self {
        Self {
            luma,
            ..Self::default()
        }
    }

    /// That of a plane, from 0 on.
    pub(super) fn of(&self, slice: &Slice, plane: usize) -> i32 {
        let more = 6 * (i32::from(slice.sequence.depth(plane)) - 8);
        let Some(at) = plane.checked_sub(1) else {
            return self.luma + more;
        };
        let value = self.luma + slice.header.chroma_quantizers[at] + self.chroma[at];
        let value = value.clamp(-more, 57);
        let value = match slice.sequence.chroma {
            Chroma::Quarter if value > 43 => value - 6,
            Chroma::Quarter if value >= 30 => CHROMA_QUANTIZERS[value as usize - 30],
            _ => value.min(51),
        };
        value + more
    }
}

impl Reader<'_> {
    /// Starts groups when a block of a side, as a power of two, does. Smaller ones start those of a
    /// block that is split.
    pub(super) fn begin_group(&mut self, (x, y): (usize, usize), size: u8, is_split: bool) {
        let settings = &self.slice.settings;
        let whole = self.slice.sequence.units.1;
        let begins = |splits: u8| {
            let least = whole.saturating_sub(splits);
            size == least || size > least && !is_split
        };
        if let Some(splits) = settings.quantizers
            && begins(splits)
        {
            self.quantizers.is_told = false;
            // those beside it only count in the same tree unit
            let last = self.quantizers.luma;
            let inside = (1 << whole) - 1;
            let of = |at: usize, x: usize, y: usize| {
                if at & inside == 0 {
                    last
                } else {
                    self.map.cell(x / 4, y / 4).quantizer.into()
                }
            };
            let left = of(x, x.wrapping_sub(1), y);
            let top = of(y, x, y.wrapping_sub(1));
            self.quantizers.luma = (left + top + 1) >> 1;
        }
        if let Some((splits, _)) = &settings.chroma_offsets
            && begins(*splits)
        {
            self.quantizers.is_chroma_told = false;
        }
    }

    /// Reads how the quantizers change, before the first coefficients of a group.
    pub(super) fn read_quantizers(&mut self, has_chroma: bool) -> Result<(), Error> {
        let slice = self.slice;
        if slice.settings.quantizers.is_some() && !self.quantizers.is_told {
            self.quantizers.is_told = true;
            let mut step = 0;
            if self.coder.flag(QUANTIZER) {
                step = 1 + self.coder.count(QUANTIZER + 1, 1, 4) as i32;
                if step == 5 {
                    step += self.coder.reader.far(0)?;
                }
                if self.coder.even() {
                    step = -step;
                }
            }
            let more = 6 * (i32::from(slice.sequence.depth) - 8);
            if step.abs() > 26 + more / 2 {
                return Err(Error::Damaged);
            }
            let sum = self.quantizers.luma + step + 52 + 2 * more;
            self.quantizers.luma = sum % (52 + more) - more;
        }
        if slice.header.has_chroma_offsets
            && has_chroma
            && !self.cell.is_lossless
            && !self.quantizers.is_chroma_told
            && let Some((_, offsets)) = &slice.settings.chroma_offsets
        {
            self.quantizers.is_chroma_told = true;
            self.quantizers.chroma = if self.coder.flag(CHROMA_QUANTIZER) {
                offsets[self.coder.count(CHROMA_QUANTIZER + 1, 1, offsets.len() - 1)]
            } else {
                [0; 2]
            };
        }
        Ok(())
    }
}
