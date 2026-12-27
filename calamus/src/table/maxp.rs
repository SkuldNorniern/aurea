//! `maxp`: the glyph count.

use crate::data::Data;

/// The maximum profile, from [`Font::maxp`](crate::Font::maxp). Only the glyph count is read.
#[derive(Clone, Copy, Debug)]
pub struct Maxp<'a>(Data<'a>);

impl<'a> Maxp<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        (data.len() >= 6).then_some(Self(data))
    }

    /// How many glyphs the face has.
    pub fn glyph_count(&self) -> u16 {
        self.0.u16(4).unwrap_or(0)
    }
}
