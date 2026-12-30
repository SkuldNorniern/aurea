//! What a sequence tells of its colours.

use super::Bits;
use crate::{Error, YuvColors, YuvMatrix, YuvTransfer};

/// The range and the codes of colours.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Codes {
    full_range: bool,
    transfer: u8,
    matrix: u8,
}

impl Default for Codes {
    fn default() -> Self {
        Self {
            full_range: false,
            transfer: 2,
            matrix: 2,
        }
    }
}

impl Codes {
    /// Reads the first part of what is told on how pictures are shown, the same in H.264 and H.265.
    pub(crate) fn read(bits: &mut Bits<'_>) -> Self {
        /// A shape of pixels that follows.
        const OWN_SHAPE: u32 = 255;
        let mut codes = Self::default();
        if bits.flag() && bits.bits(8) == OWN_SHAPE {
            bits.skip(32);
        }
        if bits.flag() {
            bits.skip(1);
        }
        if bits.flag() {
            bits.skip(3);
            codes.full_range = bits.flag();
            if bits.flag() {
                bits.skip(8);
                codes.transfer = bits.bits(8) as u8;
                codes.matrix = bits.bits(8) as u8;
            }
        }
        codes
    }

    /// The colours of video of so many rows.
    pub(crate) fn colors(self, rows: u32) -> Result<YuvColors, Error> {
        let matrix = match self.matrix {
            // red, green and blue
            0 => return Err(Error::Unsupported),
            1 => YuvMatrix::Bt709,
            4..=6 => YuvMatrix::Bt601,
            9 | 10 => YuvMatrix::Bt2020,
            _ => YuvMatrix::of_height(rows),
        };
        let colors = YuvColors::new(matrix, self.full_range);
        Ok(colors.transfer(YuvTransfer::from_code(self.transfer)))
    }
}
