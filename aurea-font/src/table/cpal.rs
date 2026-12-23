//! `CPAL`: the colours `COLR` layers are filled with.

use crate::data::Data;

/// The color palette table, from [`Font::cpal`](crate::Font::cpal).
#[derive(Clone, Copy, Debug)]
pub struct Cpal<'a> {
    data: Data<'a>,
    entries: usize,
}

impl<'a> Cpal<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        Some(Self {
            entries: data.u16_usize(2)?,
            data,
        })
    }

    /// Entry `index` of the first palette, as RGBA; `None` past the palette.
    pub fn color(&self, index: u16) -> Option<[u8; 4]> {
        let index = usize::from(index);
        if index >= self.entries {
            return None;
        }
        let records = self.data.from(self.data.offset32(8)?)?;
        let first = self.data.u16_usize(12)?;
        let at = (first + index) * 4;
        // stored blue, green, red, alpha
        let bgra = records.slice(at, 4)?.bytes();
        Some([bgra[2], bgra[1], bgra[0], bgra[3]])
    }
}
