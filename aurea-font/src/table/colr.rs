//! `COLR`: a glyph drawn as layers of other glyphs' outlines, each in a colour from `CPAL`. The
//! version 0 layers; a version 1 table keeps them too, as its plain form.

use crate::data::Data;

/// The color layers table, from [`Font::colr`](crate::Font::colr).
#[derive(Clone, Copy, Debug)]
pub struct Colr<'a> {
    bases: Data<'a>,
    layers: Data<'a>,
}

/// One layer: the outline of `glyph`, filled with palette entry `color`. Entry `0xFFFF` is the
/// text's own colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layer {
    /// The glyph whose outline the layer fills.
    pub glyph: u16,
    /// The `CPAL` entry it is filled with.
    pub color: u16,
}

/// The palette entry that stands for the text's colour.
pub const TEXT_COLOR: u16 = 0xFFFF;

const BASE: usize = 6;
const LAYER: usize = 4;

impl<'a> Colr<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        // version 1 glyphs alone leave no layers to draw
        let count = data.u16_usize(2).filter(|&count| count > 0)?;
        let layer_count = data.u16_usize(12)?;
        let bases = data.from(data.offset32(4)?)?;
        let layers = data.from(data.offset32(8)?)?;
        Some(Self {
            bases: bases.slice(0, count.checked_mul(BASE)?)?,
            layers: layers.slice(0, layer_count.checked_mul(LAYER)?)?,
        })
    }

    /// `glyph`'s layers, bottom first; `None` when it has none.
    pub fn layers(&self, glyph: u16) -> Option<impl Iterator<Item = Layer> + 'a> {
        // the base records are sorted by glyph
        let (mut lo, mut hi) = (0, self.bases.len() / BASE);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = mid * BASE;
            let id = self.bases.u16(at)?;
            if id < glyph {
                lo = mid + 1;
            } else if id > glyph {
                hi = mid;
            } else {
                let first = self.bases.u16_usize(at + 2)?;
                let count = self.bases.u16_usize(at + 4)?;
                let records = self.layers.slice(first * LAYER, count * LAYER)?;
                return (count > 0).then(|| {
                    (0..count).filter_map(move |i| {
                        Some(Layer {
                            glyph: records.u16(i * LAYER)?,
                            color: records.u16(i * LAYER + 2)?,
                        })
                    })
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn a_glyph_finds_its_layers_and_others_have_none() {
        // two bases: glyph 3 with layers 0..2, glyph 9 with layer 2
        let mut t: Vec<u8> = Vec::new();
        t.extend([0, 0, 0, 2, 0, 0, 0, 14, 0, 0, 0, 26, 0, 3]);
        t.extend([0, 3, 0, 0, 0, 2, 0, 9, 0, 2, 0, 1]);
        t.extend([0, 5, 0, 1, 0, 6, 0xFF, 0xFF, 0, 7, 0, 0]);
        let colr = Colr::new(Data::new(&t)).expect("table");
        let three: Vec<Layer> = colr.layers(3).expect("layers").collect();
        let text = Layer {
            glyph: 6,
            color: TEXT_COLOR,
        };
        assert_eq!(three, [Layer { glyph: 5, color: 1 }, text]);
        assert_eq!(colr.layers(9).expect("layers").count(), 1);
        assert!(colr.layers(4).is_none());
    }

    #[test]
    fn a_table_without_base_glyphs_is_none() {
        let mut t = [0; 34];
        t[1] = 1;
        assert!(Colr::new(Data::new(&t)).is_none());
    }
}
