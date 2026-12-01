//! `name`: the face's names, such as its family and full name.
//!
//! Records in UTF-16 (Unicode and Windows platforms) and Mac Roman are read; others are skipped.

use core::char::{REPLACEMENT_CHARACTER, decode_utf16};
use core::fmt::{self, Write};

use crate::data::Data;

/// A name id.
pub type NameId = u16;

/// The family a face belongs to, up to four styles each.
pub const FAMILY: NameId = 1;
/// The style within the family, such as "Bold".
pub const SUBFAMILY: NameId = 2;
/// The family and style together.
pub const FULL: NameId = 4;
/// The PostScript name.
pub const POSTSCRIPT: NameId = 6;
/// The family without the four-style limit.
pub const TYPOGRAPHIC_FAMILY: NameId = 16;

const UNICODE: u16 = 0;
const MAC: u16 = 1;
const WINDOWS: u16 = 3;
const RECORD: usize = 12;

/// The name table.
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
                english: match platform {
                    WINDOWS => language & 0x3ff == 0x09,
                    MAC => language == 0,
                    _ => false,
                },
            })
        })
    }

    /// The English string for `id`, else the first readable one.
    pub fn english_or_first(&self, id: NameId) -> Option<NameString<'a>> {
        self.strings(id)
            .find(|s| s.english)
            .or_else(|| self.strings(id).next())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf16,
    MacRoman,
}

/// One name, decoded as it is read.
#[derive(Clone, Copy, Debug)]
pub struct NameString<'a> {
    bytes: &'a [u8],
    encoding: Encoding,
    english: bool,
}

impl<'a> NameString<'a> {
    /// Whether the string is in an English language.
    pub fn is_english(&self) -> bool {
        self.english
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
    use super::{FAMILY, FULL, NameId, POSTSCRIPT, SUBFAMILY, TYPOGRAPHIC_FAMILY};
    use crate::Font;
    use skrifa::MetadataProvider;
    use skrifa::raw::types::NameId as SkrifaId;
    use std::fs::read;
    use std::string::String;
    use std::vec::Vec;

    const TUFFY: &[u8] = include_bytes!("../../../aurea-render/fonts/Tuffy.ttf");

    fn same_as_skrifa(bytes: &[u8], index: u32) {
        let ours = Font::from_index(bytes, index)
            .expect("face")
            .name()
            .expect("name");
        let theirs = skrifa::FontRef::from_index(bytes, index).expect("face");
        for id in [FAMILY, SUBFAMILY, FULL, POSTSCRIPT, TYPOGRAPHIC_FAMILY] {
            let want: Vec<String> = theirs
                .localized_strings(SkrifaId::new(id))
                .map(|s| s.chars().collect())
                .collect();
            let got: Vec<String> = ours.strings(id).map(|s| s.chars().collect()).collect();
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
        same_as_skrifa(TUFFY, 0);
        for (path, faces) in [
            ("C:/Windows/Fonts/malgun.ttf", 1),
            ("C:/Windows/Fonts/simsun.ttc", 2),
            ("C:/Windows/Fonts/arial.ttf", 1),
            ("C:/Windows/Fonts/symbol.ttf", 1),
            ("/System/Library/Fonts/Helvetica.ttc", 2),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 1),
        ] {
            if let Ok(bytes) = read(path) {
                (0..faces).for_each(|i| same_as_skrifa(&bytes, i));
            }
        }
    }

    #[test]
    fn mac_roman_names_decode() {
        let _: NameId = FAMILY;
        assert_eq!(super::mac_roman(b'A'), 'A');
        assert_eq!(super::mac_roman(0x8a), 'ä');
        assert_eq!(super::mac_roman(0xdb), '€');
        assert_eq!(super::mac_roman(0xff), 'ˇ');
    }
}
