//! A face's table directory, read from a font file or one face of a collection.

use core::{error, fmt};

use crate::bitmap::ColorBitmap;
use crate::data::Data;
use crate::table::{
    cbdt::Cbdt, cff::Cff, cmap::Cmap, colr::Colr, cpal::Cpal, fvar::Fvar, glyf::Glyf, gsub::Gsub,
    gvar::Gvar, head::Head, hhea::Hhea, hmtx::Hmtx, maxp::Maxp, name::Name, os2::Os2, post::Post,
    sbix::Sbix,
};

/// A table tag, four ASCII bytes such as `*b"cmap"`.
pub type Tag = [u8; 4];

/// Why bytes give no face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The bytes don't start like a font or collection.
    NotAFont,
    /// A header or table record runs past the end.
    Truncated,
    /// A collection has no face at that index.
    NoFace,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAFont => "not a font",
            Self::Truncated => "font data is cut short",
            Self::NoFace => "no face at that index",
        })
    }
}

impl error::Error for Error {}

const COLLECTION: Tag = *b"ttcf";
/// Face versions: TrueType outlines, CFF outlines, and Apple's TrueType tag.
const TRUETYPE: Tag = [0, 1, 0, 0];
const CFF: Tag = *b"OTTO";
const APPLE: Tag = *b"true";
const RECORD: usize = 16;

/// One face: the whole file's bytes and this face's table records.
///
/// Nothing is copied. Tables are read from `bytes` when asked for, so the font borrows them.
///
/// ```
/// use aurea_font::Font;
///
/// fn glyph_count(bytes: &[u8]) -> Option<u16> {
///     let font = Font::from_index(bytes, 0).ok()?;
///     font.maxp().map(|maxp| maxp.glyph_count())
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Font<'a> {
    data: Data<'a>,
    records: Data<'a>,
}

impl<'a> Font<'a> {
    /// The face at `index` of `bytes`: 0 for a single font, any face of a collection. Errors when
    /// the bytes don't start like a font, a header or table record runs past the end, or there is
    /// no face at `index`.
    pub fn from_index(bytes: &'a [u8], index: u32) -> Result<Self, Error> {
        let data = Data::new(bytes);
        let start = if data.tag(0).ok_or(Error::NotAFont)? == COLLECTION {
            let count = data.u32(8).ok_or(Error::Truncated)?;
            if index >= count {
                return Err(Error::NoFace);
            }
            let at = usize::try_from(index).map_err(|_| Error::NoFace)? * 4 + 12;
            data.offset32(at).ok_or(Error::Truncated)?
        } else if index == 0 {
            0
        } else {
            return Err(Error::NoFace);
        };
        let version = data.tag(start).ok_or(Error::Truncated)?;
        if ![TRUETYPE, CFF, APPLE].contains(&version) {
            return Err(Error::NotAFont);
        }
        let count = data.u16_usize(start + 4).ok_or(Error::Truncated)?;
        let records = data
            .slice(start + 12, count * RECORD)
            .ok_or(Error::Truncated)?;
        Ok(Self { data, records })
    }

    /// How many faces `bytes` holds: the collection's count, or 1 for anything that is not a
    /// collection.
    ///
    /// ```
    /// use aurea_font::Font;
    ///
    /// fn each_face(bytes: &[u8]) -> usize {
    ///     (0..Font::face_count(bytes))
    ///         .filter(|&i| Font::from_index(bytes, i).is_ok())
    ///         .count()
    /// }
    /// ```
    pub fn face_count(bytes: &[u8]) -> u32 {
        let data = Data::new(bytes);
        if data.tag(0) == Some(COLLECTION) {
            data.u32(8).unwrap_or(0)
        } else {
            1
        }
    }

    /// The bytes the face was read from. For a collection that is the whole collection.
    pub fn bytes(&self) -> &'a [u8] {
        self.data.bytes()
    }

    /// The raw bytes of table `tag`, when the face has it and it lies inside the file. Use the
    /// typed methods for the tables they read.
    ///
    /// ```
    /// use aurea_font::Font;
    ///
    /// fn head_len(font: &Font) -> Option<usize> {
    ///     font.table(*b"head").map(|head| head.len())
    /// }
    /// ```
    pub fn table(&self, tag: Tag) -> Option<Data<'a>> {
        self.located(tag).map(|(_, data)| data)
    }

    /// The table `tag` and where it starts in the file.
    fn located(&self, tag: Tag) -> Option<(usize, Data<'a>)> {
        let at = (0..self.records.len() / RECORD)
            .map(|i| i * RECORD)
            .find(|&at| self.records.tag(at) == Some(tag))?;
        let offset = self.records.offset32(at + 8)?;
        let len = self.records.offset32(at + 12)?;
        Some((offset, self.data.slice(offset, len)?))
    }

    /// Whether the face has the table `tag`.
    pub fn has_table(&self, tag: Tag) -> bool {
        self.table(tag).is_some()
    }

    /// The font header, or Apple's `bhed` in a bitmap-only face, as FreeType reads it.
    pub fn head(&self) -> Option<Head<'a>> {
        self.table(*b"head")
            .or_else(|| self.table(*b"bhed"))
            .and_then(Head::new)
    }

    /// The glyph count.
    pub fn maxp(&self) -> Option<Maxp<'a>> {
        self.table(*b"maxp").and_then(Maxp::new)
    }

    /// Weight, width, style flags and typographic metrics.
    pub fn os2(&self) -> Option<Os2<'a>> {
        self.table(*b"OS/2").and_then(Os2::new)
    }

    /// Italic angle, underline and fixed pitch.
    pub fn post(&self) -> Option<Post<'a>> {
        self.table(*b"post").and_then(Post::new)
    }

    /// Apple's color bitmaps.
    pub fn sbix(&self) -> Option<Sbix<'a>> {
        let glyphs = self.maxp()?.glyph_count();
        self.table(*b"sbix")
            .and_then(|data| Sbix::new(data, glyphs))
    }

    /// Google's color bitmaps, `CBLC` with `CBDT`.
    pub fn cbdt(&self) -> Option<Cbdt<'a>> {
        Cbdt::new(self.table(*b"CBLC")?, self.table(*b"CBDT")?)
    }

    /// Color layers of outlines, as Windows' emoji font keeps them.
    pub fn colr(&self) -> Option<Colr<'a>> {
        self.table(*b"COLR").and_then(Colr::new)
    }

    /// The colors of `COLR`'s layers.
    pub fn cpal(&self) -> Option<Cpal<'a>> {
        self.table(*b"CPAL").and_then(Cpal::new)
    }

    /// `glyph`'s color picture at the size closest to `ppem`, from `sbix` or `CBDT`; `None` for a
    /// glyph drawn from its outline.
    pub fn color_bitmap(&self, glyph: u16, ppem: u16) -> Option<ColorBitmap<'a>> {
        self.sbix()
            .and_then(|sbix| sbix.bitmap(glyph, ppem))
            .or_else(|| self.cbdt()?.bitmap(glyph, ppem))
    }

    /// Horizontal line metrics.
    pub fn hhea(&self) -> Option<Hhea<'a>> {
        self.table(*b"hhea").and_then(Hhea::new)
    }

    /// Glyph advances and side bearings.
    pub fn hmtx(&self) -> Option<Hmtx<'a>> {
        let long = self.hhea()?.long_metrics();
        self.table(*b"hmtx").and_then(|data| Hmtx::new(data, long))
    }

    /// Variation axes, for a variable font.
    pub fn fvar(&self) -> Option<Fvar<'a>> {
        self.table(*b"fvar").and_then(Fvar::new)
    }

    /// The face's names, such as its family and full name.
    pub fn name(&self) -> Option<Name<'a>> {
        self.table(*b"name").and_then(Name::new)
    }

    /// PostScript outlines, when the face has them.
    pub fn cff(&self) -> Option<Cff<'a>> {
        self.table(*b"CFF ").and_then(Cff::new)
    }

    /// How TrueType points move, in a variable font. To draw varied glyphs use
    /// [`Outlines::draw_at`](crate::Outlines::draw_at), this is for doing it by hand.
    pub fn gvar(&self) -> Option<Gvar<'a>> {
        self.table(*b"gvar").and_then(Gvar::new)
    }

    /// TrueType outlines, when the face has them.
    pub fn glyf(&self) -> Option<Glyf<'a>> {
        let long = self.head()?.long_offsets();
        let count = self.maxp()?.glyph_count();
        Some(Glyf::new(
            self.table(*b"loca")?,
            self.table(*b"glyf")?,
            long,
            count,
        ))
    }

    /// Glyph substitutions. Only single substitutions are applied.
    pub fn gsub(&self) -> Option<Gsub<'a>> {
        self.table(*b"GSUB").and_then(Gsub::new)
    }

    /// The best character map for Unicode text. See [`Cmap`] for how it is picked.
    ///
    /// ```
    /// use aurea_font::Font;
    ///
    /// fn glyph_for(font: &Font, ch: char) -> Option<u16> {
    ///     font.cmap()?.map(ch)
    /// }
    /// ```
    pub fn cmap(&self) -> Option<Cmap<'a>> {
        let (offset, data) = self.located(*b"cmap")?;
        Cmap::new(data, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, Font};

    use crate::samples::TUFFY;

    #[test]
    fn bad_bytes_and_indices_are_errors() {
        assert_eq!(Font::from_index(b"nope", 0).err(), Some(Error::NotAFont));
        assert_eq!(
            Font::from_index(&TUFFY[..20], 0).err(),
            Some(Error::Truncated)
        );
        assert_eq!(Font::from_index(TUFFY, 1).err(), Some(Error::NoFace));
        assert_eq!(
            Font::from_index(b"ttcf\0\x01\0\0\0\0\0\x01", 1).err(),
            Some(Error::NoFace)
        );
    }
}
