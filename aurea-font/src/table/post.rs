//! `post`: italic angle, underline and fixed pitch. Glyph names are not read.

use crate::data::Data;

/// The PostScript table's header, from [`Font::post`](crate::Font::post).
#[derive(Clone, Copy, Debug)]
pub struct Post<'a>(Data<'a>);

impl<'a> Post<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        (data.len() >= 16).then_some(Self(data))
    }

    /// Italic angle in degrees, counter-clockwise from vertical: negative leans right.
    pub fn italic_angle(&self) -> f32 {
        self.0.fixed(4).unwrap_or(0.0)
    }

    /// Underline position (top of the stroke, negative below the baseline) and thickness.
    pub fn underline(&self) -> [i16; 2] {
        [8, 10].map(|at| self.0.i16(at).unwrap_or(0))
    }

    /// Whether every glyph has the same advance.
    pub fn is_fixed_pitch(&self) -> bool {
        self.0.u32(12).is_some_and(|v| v != 0)
    }
}
