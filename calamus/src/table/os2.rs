//! `OS/2`: weight, width, style flags and the typographic and Windows metrics.

use core::array::from_fn;

use crate::data::Data;

/// The OS/2 and Windows metrics table, from [`Font::os2`](crate::Font::os2). Fields a version
/// lacks read as their default, and the version 2 ones as `None`.
#[derive(Clone, Copy, Debug)]
pub struct Os2<'a>(Data<'a>);

/// `fsSelection` bits.
const ITALIC: u16 = 1;
const USE_TYPO_METRICS: u16 = 1 << 7;
const OBLIQUE: u16 = 1 << 9;

impl<'a> Os2<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        (data.len() >= 78).then_some(Self(data))
    }

    /// The table version, 0 to 5.
    pub fn version(&self) -> u16 {
        self.0.u16(0).unwrap_or(0)
    }

    /// Weight class, 1 to 1000: 400 regular, 700 bold.
    pub fn weight_class(&self) -> u16 {
        self.0.u16(4).unwrap_or(400)
    }

    /// Width class, 1 (ultra condensed) to 9 (ultra expanded); 5 is normal.
    pub fn width_class(&self) -> u16 {
        self.0.u16(6).unwrap_or(5)
    }

    /// The ten PANOSE classification bytes.
    pub fn panose(&self) -> [u8; 10] {
        from_fn(|i| self.0.u8(32 + i).unwrap_or(0))
    }

    /// The `fsSelection` flags.
    pub fn selection(&self) -> u16 {
        self.0.u16(62).unwrap_or(0)
    }

    /// Whether the face is italic.
    pub fn is_italic(&self) -> bool {
        self.selection() & ITALIC != 0
    }

    /// Whether the face is oblique.
    pub fn is_oblique(&self) -> bool {
        self.selection() & OBLIQUE != 0
    }

    /// Whether line metrics come from the typographic values rather than `hhea`.
    pub fn use_typo_metrics(&self) -> bool {
        self.selection() & USE_TYPO_METRICS != 0
    }

    /// Typographic ascender, descender (negative below the baseline) and line gap.
    pub fn typo(&self) -> [i16; 3] {
        [68, 70, 72].map(|at| self.0.i16(at).unwrap_or(0))
    }

    /// Windows clipping ascent and descent, both positive.
    pub fn win(&self) -> [u16; 2] {
        [74, 76].map(|at| self.0.u16(at).unwrap_or(0))
    }

    /// x height, from version 2.
    pub fn x_height(&self) -> Option<i16> {
        (self.version() >= 2).then(|| self.0.i16(86)).flatten()
    }

    /// Cap height, from version 2.
    pub fn cap_height(&self) -> Option<i16> {
        (self.version() >= 2).then(|| self.0.i16(88)).flatten()
    }

    /// Strikeout thickness and offset above the baseline, in that order.
    pub fn strikeout(&self) -> [i16; 2] {
        [26, 28].map(|at| self.0.i16(at).unwrap_or(0))
    }
}
