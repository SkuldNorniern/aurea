//! `hhea`: horizontal line metrics and how many glyphs have their own advance in `hmtx`.

use crate::data::Data;

/// The horizontal header, from [`Font::hhea`](crate::Font::hhea).
#[derive(Clone, Copy, Debug)]
pub struct Hhea<'a>(Data<'a>);

impl<'a> Hhea<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        (data.len() >= 36).then_some(Self(data))
    }

    /// Ascender, descender (negative below the baseline) and line gap.
    pub fn line(&self) -> [i16; 3] {
        [4, 6, 8].map(|at| self.0.i16(at).unwrap_or(0))
    }

    /// How many glyphs have a full metric record in `hmtx`; the rest share the last advance.
    pub fn long_metrics(&self) -> u16 {
        self.0.u16(34).unwrap_or(0)
    }
}
