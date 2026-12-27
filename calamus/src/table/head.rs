//! `head`: the font header.

use crate::data::Data;

/// The font header, from [`Font::head`](crate::Font::head).
#[derive(Clone, Copy, Debug)]
pub struct Head<'a>(Data<'a>);

impl<'a> Head<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        (data.len() >= 54).then_some(Self(data))
    }

    /// Design units per em, 16 to 16384.
    pub fn units_per_em(&self) -> u16 {
        self.0.u16(18).unwrap_or(1000)
    }

    /// The bounds of every glyph: x min, y min, x max, y max, in design units.
    pub fn bounds(&self) -> [i16; 4] {
        [36, 38, 40, 42].map(|at| self.0.i16(at).unwrap_or(0))
    }

    /// Bold is bit 0, italic bit 1.
    pub fn mac_style(&self) -> u16 {
        self.0.u16(44).unwrap_or(0)
    }

    /// Whether `loca` holds 32-bit offsets rather than 16-bit halves.
    pub fn long_offsets(&self) -> bool {
        self.0.i16(50) == Some(1)
    }
}
