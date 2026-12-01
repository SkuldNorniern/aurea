//! `cmap`: characters to glyphs.
//!
//! A face has one or more subtables, each for a platform and encoding. [`Cmap::new`] keeps the one
//! that covers the most of Unicode: a full-repertoire map first, then a BMP map, then a symbol map.
//! Formats 0, 4, 6, 12 and 13 are read.

use crate::data::Data;

/// The chosen subtable of a face's character map.
#[derive(Clone, Copy, Debug)]
pub struct Cmap<'a> {
    table: Data<'a>,
    symbol: bool,
}

/// How well a (platform, encoding) pair covers Unicode, best first, or `None` when not Unicode.
fn rank(platform: u16, encoding: u16) -> Option<u8> {
    match (platform, encoding) {
        (3, 10) | (0, 4 | 6) => Some(0),
        (3, 1) | (0, 0..=3) => Some(1),
        (3, 0) => Some(2),
        _ => None,
    }
}

impl<'a> Cmap<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        let count = data.u16_usize(2)?;
        let mut best: Option<(u8, Data<'a>, bool)> = None;
        for i in 0..count {
            let at = 4 + i * 8;
            let (Some(platform), Some(encoding)) = (data.u16(at), data.u16(at + 2)) else {
                break;
            };
            let Some(rank) = rank(platform, encoding) else {
                continue;
            };
            let Some(table) = data.offset32(at + 4).and_then(|o| data.from(o)) else {
                continue;
            };
            let readable = matches!(table.u16(0), Some(0 | 4 | 6 | 12 | 13));
            if readable && best.is_none_or(|(r, ..)| rank < r) {
                best = Some((rank, table, platform == 3 && encoding == 0));
            }
        }
        best.map(|(_, table, symbol)| Self { table, symbol })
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
    use crate::Font;
    use skrifa::MetadataProvider;
    use std::fs::read;

    const TUFFY: &[u8] = include_bytes!("../../../aurea-render/fonts/Tuffy.ttf");

    /// Every scalar value maps as skrifa maps it.
    fn same_as_skrifa(bytes: &[u8], index: u32) -> usize {
        let ours = Font::from_index(bytes, index)
            .expect("face")
            .cmap()
            .expect("cmap");
        let theirs = skrifa::FontRef::from_index(bytes, index)
            .expect("face")
            .charmap();
        let mut mapped = 0;
        for ch in (0..=0x10_ffff).filter_map(char::from_u32) {
            let want = theirs.map(ch).map(|g| g.to_u32()).filter(|&g| g != 0);
            assert_eq!(ours.map(ch).map(u32::from), want, "U+{:04X}", u32::from(ch));
            mapped += usize::from(want.is_some());
        }
        mapped
    }

    #[test]
    fn tuffy_maps_like_skrifa() {
        assert!(same_as_skrifa(TUFFY, 0) > 200);
    }

    /// Installed fonts with format 4, 12 and collections, where present.
    #[test]
    fn installed_fonts_map_like_skrifa() {
        for (path, faces) in [
            ("C:/Windows/Fonts/malgun.ttf", 1),
            ("C:/Windows/Fonts/seguiemj.ttf", 1),
            ("C:/Windows/Fonts/simsun.ttc", 2),
            ("C:/Windows/Fonts/symbol.ttf", 1),
            ("/System/Library/Fonts/Helvetica.ttc", 2),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 1),
        ] {
            let Ok(bytes) = read(path) else {
                continue;
            };
            for index in 0..faces {
                assert!(same_as_skrifa(&bytes, index) > 0, "{path} face {index}");
            }
        }
    }
}
