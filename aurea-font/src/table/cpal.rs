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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_read_as_rgba_from_the_first_palette() {
        // one palette of two entries, its records after the header
        let t = [
            0, 0, 0, 2, 0, 1, 0, 2, 0, 0, 0, 14, 0, 0, 30, 20, 10, 255, 3, 2, 1, 128,
        ];
        let cpal = Cpal::new(Data::new(&t)).expect("table");
        assert_eq!(cpal.color(0), Some([10, 20, 30, 255]));
        assert_eq!(cpal.color(1), Some([1, 2, 3, 128]));
        assert_eq!(cpal.color(2), None);
    }
}
