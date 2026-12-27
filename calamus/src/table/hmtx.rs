//! `hmtx`: each glyph's advance and left side bearing.

use crate::data::Data;

/// The horizontal metrics, with the count of full records from `hhea`. From
/// [`Font::hmtx`](crate::Font::hmtx).
#[derive(Clone, Copy, Debug)]
pub struct Hmtx<'a> {
    data: Data<'a>,
    long: usize,
}

impl<'a> Hmtx<'a> {
    pub(crate) fn new(data: Data<'a>, long: u16) -> Option<Self> {
        let long = usize::from(long);
        (long > 0 && data.len() >= long * 4).then_some(Self { data, long })
    }

    /// The advance of `glyph` in design units. Glyphs past the full records take the last one's.
    pub fn advance(&self, glyph: u16) -> Option<u16> {
        let i = usize::from(glyph).min(self.long - 1);
        self.data.u16(i * 4)
    }

    /// The left side bearing of `glyph` in design units.
    pub fn side_bearing(&self, glyph: u16) -> Option<i16> {
        let g = usize::from(glyph);
        match g.checked_sub(self.long) {
            None => self.data.i16(g * 4 + 2),
            Some(rest) => self.data.i16(self.long * 4 + rest * 2),
        }
    }
}
