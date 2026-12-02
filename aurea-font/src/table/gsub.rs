//! `GSUB`: glyph substitution. Reads the script, language system, feature and lookup lists, and
//! applies single substitutions (lookup type 1, also when wrapped in an extension, type 7). Other
//! lookup types are skipped, so a feature built only from them leaves its glyphs alone.

use core::cmp::Ordering;

use crate::data::Data;
use crate::font::Tag;

/// `requiredFeatureIndex` when a language system has no required feature.
const NO_FEATURE: u16 = 0xffff;
const SINGLE: u16 = 1;
const EXTENSION: u16 = 7;

/// The glyph substitution table of a face, from [`Font::gsub`](crate::Font::gsub).
///
/// ```
/// use aurea_font::Font;
///
/// fn tabular(font: &Font, glyph: u16) -> u16 {
///     font.gsub()
///         .map_or(glyph, |gsub| gsub.substitute(*b"tnum", glyph))
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Gsub<'a> {
    scripts: Data<'a>,
    features: Data<'a>,
    lookups: Data<'a>,
}

/// The table at the `Offset16` stored at `at`, relative to `list`.
fn offset_table(list: Data, at: usize) -> Option<Data> {
    list.from(list.u16_usize(at)?)
}

/// The number of records a list starts with.
fn count(list: Data) -> usize {
    list.u16_usize(0).unwrap_or(0)
}

/// The tag and table of the record at `at` in a list of tagged `Offset16`s.
fn record(list: Data, at: usize) -> Option<(Tag, Data)> {
    Some((list.tag(at)?, offset_table(list, at + 4)?))
}

/// The index of `glyph` in a format 1 coverage table, which lists the glyphs in order.
fn listed(coverage: Data, glyph: u16) -> Option<usize> {
    let (mut lo, mut hi) = (0, coverage.u16_usize(2)?);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match coverage.u16(4 + 2 * mid)?.cmp(&glyph) {
            Ordering::Less => lo = mid + 1,
            Ordering::Greater => hi = mid,
            Ordering::Equal => return Some(mid),
        }
    }
    None
}

/// The index of `glyph` in a format 2 coverage table, whose ranges carry the first index.
fn ranged(coverage: Data, glyph: u16) -> Option<usize> {
    let (mut lo, mut hi) = (0, coverage.u16_usize(2)?);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let at = 4 + 6 * mid;
        let (start, end) = (coverage.u16(at)?, coverage.u16(at + 2)?);
        if glyph < start {
            hi = mid;
        } else if glyph > end {
            lo = mid + 1;
        } else {
            return Some(coverage.u16_usize(at + 4)? + usize::from(glyph - start));
        }
    }
    None
}

/// The index of `glyph` in a `Coverage` table, when the table lists it.
fn coverage_index(coverage: Data, glyph: u16) -> Option<usize> {
    match coverage.u16(0)? {
        1 => listed(coverage, glyph),
        2 => ranged(coverage, glyph),
        _ => None,
    }
}

/// The substitute `glyph` gets from a single substitution subtable, in format 1 or 2.
fn single_subtable(subtable: Data, glyph: u16) -> Option<u16> {
    let index = coverage_index(offset_table(subtable, 2)?, glyph)?;
    match subtable.u16(0)? {
        1 => Some(glyph.wrapping_add_signed(subtable.i16(4)?)),
        2 => (index < subtable.u16_usize(4)?)
            .then(|| subtable.u16(6 + 2 * index))
            .flatten(),
        _ => None,
    }
}

impl<'a> Gsub<'a> {
    /// The table in `data`, when its version is 1.x and its lists lie inside it.
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        if data.u16(0)? != 1 {
            return None;
        }
        Some(Self {
            scripts: data.from(data.u16_usize(4)?)?,
            features: data.from(data.u16_usize(6)?)?,
            lookups: data.from(data.u16_usize(8)?)?,
        })
    }

    /// The script tags, in the order the table lists them.
    pub fn scripts(&self) -> impl Iterator<Item = Tag> + 'a {
        let list = self.scripts;
        (0..count(list)).filter_map(move |i| list.tag(2 + 6 * i))
    }

    /// The feature tags, in the order the table lists them.
    pub fn features(&self) -> impl Iterator<Item = Tag> + 'a {
        let list = self.features;
        (0..count(list)).filter_map(move |i| list.tag(2 + 6 * i))
    }

    /// `glyph` after the single substitutions of `feature`. The features come from the default
    /// language system of script `DFLT`, else `latn`, else the first script: the required one
    /// first, then the listed ones, each with its lookups in order. A glyph no lookup covers comes
    /// back unchanged.
    pub fn substitute(&self, feature: Tag, glyph: u16) -> u16 {
        let Some(langsys) = self.default_langsys() else {
            return glyph;
        };
        let required = langsys.u16(2).filter(|&i| i != NO_FEATURE);
        let listed =
            (0..langsys.u16_usize(4).unwrap_or(0)).filter_map(|i| langsys.u16_usize(6 + 2 * i));
        let mut glyph = glyph;
        for index in required.map(usize::from).into_iter().chain(listed) {
            let Some((tag, table)) = self.feature(index) else {
                continue;
            };
            if tag != feature {
                continue;
            }
            for j in 0..table.u16_usize(2).unwrap_or(0) {
                if let Some(lookup) = table.u16_usize(4 + 2 * j) {
                    glyph = self.single(lookup, glyph).unwrap_or(glyph);
                }
            }
        }
        glyph
    }

    fn script(&self, tag: Tag) -> Option<Data<'a>> {
        (0..count(self.scripts))
            .filter_map(|i| record(self.scripts, 2 + 6 * i))
            .find(|(t, _)| *t == tag)
            .map(|(_, table)| table)
    }

    fn default_langsys(&self) -> Option<Data<'a>> {
        let script = self
            .script(*b"DFLT")
            .or_else(|| self.script(*b"latn"))
            .or_else(|| record(self.scripts, 2).map(|(_, table)| table))?;
        let at = script.u16_usize(0).filter(|&at| at != 0)?;
        script.from(at)
    }

    fn feature(&self, index: usize) -> Option<(Tag, Data<'a>)> {
        if index >= count(self.features) {
            return None;
        }
        record(self.features, 2 + 6 * index)
    }

    fn lookup(&self, index: usize) -> Option<Data<'a>> {
        if index >= count(self.lookups) {
            return None;
        }
        offset_table(self.lookups, 2 + 2 * index)
    }

    /// The substitute of `glyph` under lookup `index`, from the first subtable that covers it.
    fn single(&self, index: usize, glyph: u16) -> Option<u16> {
        let lookup = self.lookup(index)?;
        let wrapped = lookup.u16(0)?;
        (0..lookup.u16_usize(4)?).find_map(|i| {
            let subtable = offset_table(lookup, 6 + 2 * i)?;
            let (kind, subtable) = if wrapped == EXTENSION {
                (subtable.u16(2)?, subtable.from(subtable.offset32(4)?)?)
            } else {
                (wrapped, subtable)
            };
            (kind == SINGLE)
                .then(|| single_subtable(subtable, glyph))
                .flatten()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Gsub;
    use crate::Font;
    use crate::data::Data;
    use crate::samples::{SANS, TUFFY};
    use std::vec::Vec;

    fn gsub_of(bytes: &[u8]) -> Option<Gsub<'_>> {
        Font::from_index(bytes, 0).ok()?.gsub()
    }

    fn digit_glyphs(font: &Font) -> Vec<u16> {
        let cmap = font.cmap().expect("cmap");
        ('0'..='9').map(|c| cmap.map(c).expect("digit")).collect()
    }

    #[test]
    fn tabular_digits_share_one_advance() {
        let font = Font::from_index(SANS, 0).expect("sans");
        let gsub = font.gsub().expect("GSUB");
        let hmtx = font.hmtx().expect("hmtx");
        let advance = |g: u16| hmtx.advance(g).expect("advance");
        let proportional: Vec<u16> = digit_glyphs(&font).into_iter().map(advance).collect();
        assert!(
            proportional.iter().any(|&a| a != proportional[0]),
            "{proportional:?}"
        );
        let tabular: Vec<u16> = digit_glyphs(&font)
            .into_iter()
            .map(|g| advance(gsub.substitute(*b"tnum", g)))
            .collect();
        assert!(tabular.iter().all(|&a| a == tabular[0]), "{tabular:?}");
    }

    #[test]
    fn tnum_replaces_digits_and_leaves_letters() {
        let font = Font::from_index(SANS, 0).expect("sans");
        let gsub = font.gsub().expect("GSUB");
        let digits = digit_glyphs(&font);
        let tabular: Vec<u16> = digits
            .iter()
            .map(|&g| gsub.substitute(*b"tnum", g))
            .collect();
        assert!(tabular.iter().zip(&digits).any(|(t, p)| t != p));
        let letter = font.cmap().and_then(|c| c.map('a')).expect("a");
        assert_eq!(gsub.substitute(*b"tnum", letter), letter);
        assert_eq!(gsub.substitute(*b"zzzz", digits[0]), digits[0]);
    }

    #[test]
    fn a_face_without_gsub_substitutes_nothing() {
        assert!(gsub_of(TUFFY).is_none());
    }

    #[test]
    fn the_sans_face_lists_tnum_under_dflt() {
        let gsub = gsub_of(SANS).expect("GSUB");
        assert!(gsub.scripts().any(|t| &t == b"DFLT"));
        assert!(gsub.features().any(|t| &t == b"tnum"));
    }

    /// A GSUB table with one `tnum` feature of two lookups. Lookup 0 is format 2 behind an
    /// extension: 5 becomes 9 and 6 becomes 8. Lookup 1 is format 1, adding 2 to 8 and 9.
    fn synthetic() -> Vec<u8> {
        let words = |w: &[u16]| w.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        [
            words(&[1, 0, 10, 30, 46]),
            words(&[1]),
            b"DFLT".to_vec(),
            words(&[8, 4, 0, 0, 0xffff, 1, 0]),
            words(&[1]),
            b"tnum".to_vec(),
            words(&[8, 0, 2, 0, 1]),
            words(&[2, 6, 40]),
            words(&[7, 0, 1, 8, 1, 1, 0, 8, 2, 10, 2, 9, 8, 1, 2, 5, 6]),
            words(&[1, 0, 1, 8, 1, 6, 2, 1, 2, 8, 9]),
        ]
        .concat()
    }

    #[test]
    fn a_synthetic_table_applies_extension_and_format_1_and_2_lookups() {
        let bytes = synthetic();
        let gsub = Gsub::new(Data::new(&bytes)).expect("a GSUB table");
        assert_eq!(gsub.substitute(*b"tnum", 5), 11);
        assert_eq!(gsub.substitute(*b"tnum", 6), 10);
        assert_eq!(gsub.substitute(*b"tnum", 7), 7);
        assert_eq!(gsub.substitute(*b"liga", 5), 5);
    }
}
