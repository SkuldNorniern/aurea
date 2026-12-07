//! `sbix`: Apple's color bitmaps, a PNG per glyph in strikes of set sizes.

use crate::bitmap::{ColorBitmap, better_strike, png_height};
use crate::data::Data;

const PNG: [u8; 4] = *b"png ";
const DUPE: [u8; 4] = *b"dupe";

/// The standard bitmap graphics table, from [`Font::sbix`](crate::Font::sbix).
#[derive(Clone, Copy, Debug)]
pub struct Sbix<'a> {
    data: Data<'a>,
    glyphs: u16,
}

impl<'a> Sbix<'a> {
    pub(crate) fn new(data: Data<'a>, glyphs: u16) -> Option<Self> {
        (data.len() >= 8).then_some(Self { data, glyphs })
    }

    /// The strike closest to `ppem`, and its size.
    fn strike(&self, ppem: u16) -> Option<(Data<'a>, u16)> {
        let count = self.data.u32(4)?;
        let mut best: Option<(Data<'a>, u16)> = None;
        for i in 0..usize::try_from(count).ok()? {
            // a count past the table's end stops there
            let Some(at) = self.data.offset32(8 + i * 4) else {
                break;
            };
            let Some(strike) = self.data.from(at) else {
                continue;
            };
            let Some(size) = strike.u16(0) else { continue };
            if best.is_none_or(|(_, have)| better_strike(size, have, ppem)) {
                best = Some((strike, size));
            }
        }
        best
    }

    /// `glyph`'s PNG from the strike closest to `ppem`; `None` when that strike has none for it.
    pub fn bitmap(&self, glyph: u16, ppem: u16) -> Option<ColorBitmap<'a>> {
        if glyph >= self.glyphs {
            return None;
        }
        let (strike, size) = self.strike(ppem)?;
        let mut glyph = glyph;
        // a dupe names the glyph whose picture it shares; one step, so a loop can't
        for _ in 0..2 {
            let at = 4 + usize::from(glyph) * 4;
            let (start, end) = (strike.offset32(at)?, strike.offset32(at + 4)?);
            let record = strike.slice(start, end.checked_sub(start)?)?;
            let data = record.from(8)?;
            match record.tag(4)? {
                PNG => {
                    let png = data.bytes();
                    let height = i32::try_from(png_height(png)?).ok()?;
                    return Some(ColorBitmap {
                        png,
                        ppem: size,
                        left: i32::from(record.i16(0)?),
                        top: i32::from(record.i16(2)?).checked_add(height)?,
                    });
                }
                DUPE => glyph = data.u16(0)?,
                _ => return None,
            }
        }
        None
    }
}
