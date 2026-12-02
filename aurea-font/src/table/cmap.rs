//! `cmap`: characters to glyphs.
//!
//! A face has one or more subtables, each for a platform and encoding.
//! [`Font::cmap`](crate::Font::cmap) picks like FreeType and HarfBuzz: a symbol map first, then a
//! full Unicode map, then a BMP one, the last record winning a tie. Formats 4, 12 and 13 count;
//! 0 and 6 only when nothing else is there.

use crate::data::Data;

/// The chosen subtable of a face's character map.
///
/// Keep [`Cmap::offset`] and [`Cmap::is_symbol`] next to the font bytes and rebuild with
/// [`Cmap::at`] to skip the table lookup each time.
///
/// ```
/// use aurea_font::Font;
///
/// fn glyphs(font: &Font, text: &str) -> Vec<Option<u16>> {
///     let Some(cmap) = font.cmap() else {
///         return Vec::new();
///     };
///     text.chars().map(|ch| cmap.map(ch)).collect()
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Cmap<'a> {
    table: Data<'a>,
    offset: usize,
    symbol: bool,
}

/// Subtable formats [`Cmap`] reads.
fn readable(table: Data) -> bool {
    matches!(table.u16(0), Some(0 | 4 | 6 | 12 | 13))
}

/// Rank of a (platform, encoding) pair, higher better. `None` for pairs not read, the Mac ones
/// for one.
fn kind(platform: u16, encoding: u16) -> Option<u8> {
    match (platform, encoding) {
        (3, 0) => Some(3),
        (3, 10) | (0, 4 | 6) => Some(2),
        (3, 1) | (2, _) | (0, 0..=3) => Some(1),
        _ => None,
    }
}

impl<'a> Cmap<'a> {
    /// The best subtable of the `cmap` table `data`, which starts `base` bytes into the file.
    pub(crate) fn new(data: Data<'a>, base: usize) -> Option<Self> {
        Self::best(data, base, true).or_else(|| Self::best(data, base, false))
    }

    /// The best subtable in formats 4, 12 and 13, or with `modern` off in formats 0 and 6.
    fn best(data: Data<'a>, base: usize, modern: bool) -> Option<Self> {
        let count = data.u16_usize(2)?;
        let mut best: Option<(u8, Self)> = None;
        for i in (0..count).rev() {
            let at = 4 + i * 8;
            let (Some(platform), Some(encoding)) = (data.u16(at), data.u16(at + 2)) else {
                continue;
            };
            let Some(kind) = kind(platform, encoding) else {
                continue;
            };
            let Some((offset, table)) = data
                .offset32(at + 4)
                .and_then(|o| Some((base.checked_add(o)?, data.from(o)?)))
            else {
                continue;
            };
            let format_fits = match table.u16(0) {
                Some(4 | 12 | 13) => modern,
                Some(0 | 6) => !modern,
                _ => false,
            };
            if format_fits && best.is_none_or(|(k, _)| kind > k) {
                let symbol = kind == 3;
                best = Some((
                    kind,
                    Self {
                        table,
                        offset,
                        symbol,
                    },
                ));
            }
        }
        best.map(|(_, cmap)| cmap)
    }

    /// The subtable at `offset` into the font file `bytes`, as [`Cmap::offset`] gave it. `symbol`
    /// is [`Cmap::is_symbol`] for it. `None` when the bytes there are not a format 0, 4, 6, 12 or
    /// 13 subtable.
    pub fn at(bytes: &'a [u8], offset: usize, symbol: bool) -> Option<Self> {
        let table = Data::new(bytes).from(offset)?;
        readable(table).then_some(Self {
            table,
            offset,
            symbol,
        })
    }

    /// Where the subtable starts in the font file.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Whether the map is a Windows symbol map, whose glyphs usually sit at U+F020 to U+F0FF.
    pub fn is_symbol(&self) -> bool {
        self.symbol
    }

    /// The glyph for `ch`, or `None` when the face has none (glyph 0 counts as none). A symbol map
    /// also finds U+0020 to U+00FF at U+F020 to U+F0FF, where symbol fonts keep them.
    pub fn map(&self, ch: char) -> Option<u16> {
        let c = u32::from(ch);
        let found = self.lookup(c);
        if found.is_none() && self.symbol && (0x20..=0xff).contains(&c) {
            return self.lookup(c + 0xf000);
        }
        found
    }

    fn lookup(&self, c: u32) -> Option<u16> {
        let glyph = match self.table.u16(0)? {
            0 => self.format0(c),
            4 => self.format4(c),
            6 => self.format6(c),
            12 => self.format12(c, false),
            13 => self.format12(c, true),
            _ => None,
        }?;
        (glyph != 0).then_some(glyph)
    }

    fn format0(&self, c: u32) -> Option<u16> {
        let c = usize::try_from(c).ok().filter(|&c| c < 256)?;
        self.table.u8(6 + c).map(u16::from)
    }

    fn format4(&self, c: u32) -> Option<u16> {
        let c = u16::try_from(c).ok()?;
        let t = self.table;
        let segments = t.u16_usize(6)? / 2;
        let ends = 14;
        let starts = ends + segments * 2 + 2;
        let deltas = starts + segments * 2;
        let ranges = deltas + segments * 2;
        // The first segment whose end is at or past `c`.
        let (mut lo, mut hi) = (0, segments);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if t.u16(ends + mid * 2)? < c {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let i = lo;
        if i >= segments {
            return None;
        }
        let start = t.u16(starts + i * 2)?;
        if start > c {
            return None;
        }
        let delta = t.u16(deltas + i * 2)?;
        let range = t.u16_usize(ranges + i * 2)?;
        if range == 0 {
            return Some(c.wrapping_add(delta));
        }
        let at = ranges + i * 2 + range + usize::from(c - start) * 2;
        match t.u16(at)? {
            0 => None,
            glyph => Some(glyph.wrapping_add(delta)),
        }
    }

    fn format6(&self, c: u32) -> Option<u16> {
        let first = u32::from(self.table.u16(6)?);
        let count = u32::from(self.table.u16(8)?);
        let index = c.checked_sub(first).filter(|&i| i < count)?;
        self.table.u16(10 + usize::try_from(index).ok()? * 2)
    }

    /// Formats 12 and 13: sorted groups of characters. Format 13 maps a whole group to one glyph.
    fn format12(&self, c: u32, one_glyph: bool) -> Option<u16> {
        let t = self.table;
        let count = usize::try_from(t.u32(12)?).ok()?;
        let group = |i: usize| -> Option<(u32, u32, u32)> {
            let at = 16 + i * 12;
            Some((t.u32(at)?, t.u32(at + 4)?, t.u32(at + 8)?))
        };
        let (mut lo, mut hi) = (0, count);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (start, end, glyph) = group(mid)?;
            if c < start {
                hi = mid;
            } else if c > end {
                lo = mid + 1;
            } else {
                let glyph = if one_glyph {
                    glyph
                } else {
                    glyph.checked_add(c - start)?
                };
                return u16::try_from(glyph).ok();
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Cmap;
    use crate::Data;
    use crate::{Font, samples};
    use skrifa::MetadataProvider;
    use std::vec::Vec;

    /// Every scalar value maps as skrifa maps it. A face skrifa can't map is skipped: ours may
    /// still read its format 0 or 6 map.
    fn same_as_skrifa(name: &str, bytes: &[u8], index: u32) {
        let theirs = skrifa::FontRef::from_index(bytes, index)
            .expect("face")
            .charmap();
        if !theirs.has_map() {
            return;
        }
        let ours = Font::from_index(bytes, index)
            .expect("face")
            .cmap()
            .unwrap_or_else(|| panic!("{name} {index}: no cmap here, skrifa has one"));
        assert_eq!(
            ours.is_symbol(),
            theirs.is_symbol(),
            "{name} {index} symbol"
        );
        let kept = Cmap::at(bytes, ours.offset(), ours.is_symbol()).expect("kept subtable");
        // the whole BMP, then every character skrifa maps past it
        let past_bmp = theirs.mappings().map(|(c, _)| c).filter(|&c| c > 0xffff);
        for ch in (0..=0xffff).chain(past_bmp).filter_map(char::from_u32) {
            let want = theirs.map(ch).map(|g| g.to_u32()).filter(|&g| g != 0);
            let got = ours.map(ch).map(u32::from);
            assert_eq!(got, want, "{name} {index} U+{:04X}", u32::from(ch));
            assert_eq!(kept.map(ch), ours.map(ch));
        }
    }

    /// A cmap with a (0, 3) format 6 map of ASCII, then a (3, 1) format 4 map of U+0080 alone.
    fn ascii_then_bmp() -> Vec<u8> {
        let words = |w: &[u16]| w.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<_>>();
        let mut six = words(&[6, 10 + 2 * 95, 0, 0x20, 95]);
        six.extend((1..=95u16).flat_map(u16::to_be_bytes));
        let four = words(&[
            4, 32, 0, 4, 4, 1, 0, 0x80, 0xffff, 0, 0x80, 0xffff, 1, 1, 0, 0,
        ]);
        let second = u16::try_from(20 + six.len()).expect("small");
        let mut cmap = words(&[0, 2, 0, 3, 0, 20, 3, 1, 0, second]);
        cmap.extend(six);
        cmap.extend(four);
        cmap
    }

    #[test]
    fn a_format_4_map_beats_an_earlier_format_6_one() {
        let bytes = ascii_then_bmp();
        let cmap = Cmap::new(Data::new(&bytes), 0).expect("a map");
        assert_eq!(cmap.map('\u{80}'), Some(129));
        assert_eq!(cmap.map('A'), None, "the ASCII map is not used");
    }

    #[test]
    fn every_sample_maps_like_skrifa() {
        samples::each_face(same_as_skrifa);
    }
}
