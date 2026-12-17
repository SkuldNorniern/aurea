//! `name`: the face's names, such as its family and full name.
//!
//! Records in UTF-16 (Unicode and Windows platforms) and Mac Roman are read; others are skipped.

use core::char::{REPLACEMENT_CHARACTER, decode_utf16};
use core::fmt::{self, Write};

use crate::data::Data;

/// A name id.
pub type NameId = u16;

/// The family a face belongs to, up to four styles each. See `TYPOGRAPHIC_FAMILY` for bigger
/// families.
pub const FAMILY: NameId = 1;
/// The style within the family, such as "Bold".
pub const SUBFAMILY: NameId = 2;
/// The family and style together.
pub const FULL: NameId = 4;
/// The PostScript name.
pub const POSTSCRIPT: NameId = 6;
/// The family without the four-style limit.
pub const TYPOGRAPHIC_FAMILY: NameId = 16;
/// The style within the typographic family, such as "Display Bold".
pub const TYPOGRAPHIC_SUBFAMILY: NameId = 17;

const UNICODE: u16 = 0;
const MAC: u16 = 1;
const WINDOWS: u16 = 3;
const RECORD: usize = 12;
/// Windows language id of US English.
const US_ENGLISH: u16 = 0x409;

/// The name table, from [`Font::name`](crate::Font::name). Look names up by id, such as
/// [`FAMILY`].
#[derive(Clone, Copy, Debug)]
pub struct Name<'a> {
    records: Data<'a>,
    storage: Data<'a>,
}

impl<'a> Name<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        let count = data.u16_usize(2)?;
        let storage = data.from(data.u16_usize(4)?)?;
        let records = data.slice(6, count * RECORD)?;
        Some(Self { records, storage })
    }

    /// The names in the bytes of a `name` table alone, as read from a font file without the rest of
    /// the font. `None` when the table is cut short.
    pub fn from_table(table: &'a [u8]) -> Option<Self> {
        Self::new(Data::new(table))
    }

    /// Every readable string for `id`, in table order.
    pub fn strings(&self, id: NameId) -> impl Iterator<Item = NameString<'a>> + 'a {
        let Self { records, storage } = *self;
        (0..records.len() / RECORD).filter_map(move |i| {
            let r = records.from(i * RECORD)?;
            if r.u16(6)? != id {
                return None;
            }
            let (platform, encoding, language) = (r.u16(0)?, r.u16(2)?, r.u16(4)?);
            let encoding = match (platform, encoding) {
                (UNICODE, _) | (WINDOWS, 0 | 1 | 10) => Encoding::Utf16,
                (MAC, 0) => Encoding::MacRoman,
                _ => return None,
            };
            let bytes = storage.slice(r.u16_usize(10)?, r.u16_usize(8)?)?;
            Some(NameString {
                bytes: bytes.bytes(),
                encoding,
                platform,
                language,
            })
        })
    }

    /// The US English string for `id`, else another English one, else the first readable one.
    ///
    /// ```
    /// use aurea_font::{Font, table::name::FAMILY};
    ///
    /// fn family(font: &Font) -> Option<String> {
    ///     font.name()?.english_or_first(FAMILY).map(|s| s.to_string())
    /// }
    /// ```
    pub fn english_or_first(&self, id: NameId) -> Option<NameString<'a>> {
        self.strings(id)
            .find(|s| s.platform == WINDOWS && s.language == US_ENGLISH)
            .or_else(|| self.strings(id).find(NameString::is_english))
            .or_else(|| self.strings(id).next())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf16,
    MacRoman,
}

/// One name. Its characters are decoded as they are read, and `Display` writes them out.
#[derive(Clone, Copy, Debug)]
pub struct NameString<'a> {
    bytes: &'a [u8],
    encoding: Encoding,
    platform: u16,
    language: u16,
}

impl<'a> NameString<'a> {
    /// Whether the string is in an English language.
    pub fn is_english(&self) -> bool {
        match self.platform {
            WINDOWS => self.language & 0x3ff == 0x09,
            MAC => self.language == 0,
            _ => false,
        }
    }

    /// The Windows language id (LCID, `0x409` for US English) of a Windows record; `None` for
    /// other platforms, whose language codes mean something else.
    pub fn windows_language(&self) -> Option<u16> {
        (self.platform == WINDOWS).then_some(self.language)
    }

    /// The characters. Unpaired UTF-16 surrogates come out as U+FFFD.
    pub fn chars(&self) -> impl Iterator<Item = char> + 'a {
        let bytes = self.bytes;
        let utf16 = (self.encoding == Encoding::Utf16).then(|| {
            decode_utf16(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_be_bytes(pair)),
            )
            .map(|c| c.unwrap_or(REPLACEMENT_CHARACTER))
        });
        let mac =
            (self.encoding == Encoding::MacRoman).then(|| bytes.iter().map(|&b| mac_roman(b)));
        utf16.into_iter().flatten().chain(mac.into_iter().flatten())
    }
}

impl fmt::Display for NameString<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.chars().try_for_each(|c| f.write_char(c))
    }
}

/// Mac Roman's upper half, 0x80 to 0xFF, in Unicode.
const MAC_ROMAN_HIGH: [char; 128] = [
    'Ä', 'Å', 'Ç', 'É', 'Ñ', 'Ö', 'Ü', 'á', 'à', 'â', 'ä', 'ã', 'å', 'ç', 'é', 'è', //
    'ê', 'ë', 'í', 'ì', 'î', 'ï', 'ñ', 'ó', 'ò', 'ô', 'ö', 'õ', 'ú', 'ù', 'û', 'ü', //
    '†', '°', '¢', '£', '§', '•', '¶', 'ß', '®', '©', '™', '´', '¨', '≠', 'Æ', 'Ø', //
    '∞', '±', '≤', '≥', '¥', 'µ', '∂', '∑', '∏', 'π', '∫', 'ª', 'º', 'Ω', 'æ', 'ø', //
    '¿', '¡', '¬', '√', 'ƒ', '≈', '∆', '«', '»', '…', '\u{a0}', 'À', 'Ã', 'Õ', 'Œ', 'œ', //
    '–', '—', '“', '”', '‘', '’', '÷', '◊', 'ÿ', 'Ÿ', '⁄', '€', '‹', '›', 'ﬁ', 'ﬂ', //
    '‡', '·', '‚', '„', '‰', 'Â', 'Ê', 'Á', 'Ë', 'È', 'Í', 'Î', 'Ï', 'Ì', 'Ó', 'Ô', //
    '\u{f8ff}', 'Ò', 'Ú', 'Û', 'Ù', 'ı', 'ˆ', '˜', '¯', '˘', '˙', '˚', '¸', '˝', '˛', 'ˇ',
];

fn mac_roman(b: u8) -> char {
    match b.checked_sub(0x80) {
        Some(high) => MAC_ROMAN_HIGH[usize::from(high)],
        None => char::from(b),
    }
}

#[cfg(test)]
mod tests {
    use super::{FAMILY, FULL, POSTSCRIPT, SUBFAMILY, TYPOGRAPHIC_FAMILY, TYPOGRAPHIC_SUBFAMILY};
    use crate::{Font, samples};
    use skrifa::MetadataProvider;
    use skrifa::raw::types::NameId as SkrifaId;

    fn same_as_skrifa(bytes: &[u8], index: u32) {
        let ours = Font::from_index(bytes, index)
            .expect("face")
            .name()
            .expect("name");
        let theirs = skrifa::FontRef::from_index(bytes, index).expect("face");
        for id in [
            FAMILY,
            SUBFAMILY,
            FULL,
            POSTSCRIPT,
            TYPOGRAPHIC_FAMILY,
            TYPOGRAPHIC_SUBFAMILY,
        ] {
            // skrifa gives "" for encodings it can't decode, such as Mac Korean; those are skipped
            // here, so empties are left out of both.
            let want: Vec<String> = theirs
                .localized_strings(SkrifaId::new(id))
                .map(|s| s.chars().collect())
                .filter(|s: &String| !s.is_empty())
                .collect();
            let got: Vec<String> = ours
                .strings(id)
                .map(|s| s.chars().collect())
                .filter(|s: &String| !s.is_empty())
                .collect();
            assert_eq!(got, want, "name {id}");
            let want = theirs
                .localized_strings(SkrifaId::new(id))
                .english_or_first()
                .map(|s| s.chars().collect::<String>());
            let got = ours
                .english_or_first(id)
                .map(|s| s.chars().collect::<String>());
            assert_eq!(got, want, "english name {id}");
        }
    }

    #[test]
    fn names_read_like_skrifa() {
        samples::each_face(|_, bytes, index| same_as_skrifa(bytes, index));
    }
}
