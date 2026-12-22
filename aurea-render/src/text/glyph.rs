//! Glyphs by font face and glyph id: the keys rasterizers cache them under, the font data shaping
//! and outlines read, and grayscale coverage.

use alloc::sync::Arc;
use alloc::vec::Vec;

use aurea_font::table::cmap::Cmap;
use aurea_font::{Font as OurFont, Style};
use harfrust::font::{Blob, NormalizedCoord, Variation};
use harfrust::{Font, Tag};
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::Decoration;
use skrifa::raw::TableProvider;
use skrifa::{FontRef as SkrifaFont, GlyphId, MetadataProvider};

use crate::text::fonts;
use crate::text::platform::FontRef;
use crate::types::{FontMetrics, FontStyle, FontVariation};

/// Shared font file bytes: any `AsRef<[u8]>` that is `Send` and `Sync`.
pub type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// A face a rasterizer has loaded. Ids are the rasterizer's own and mean nothing to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub u32);

/// What a face is made to be that its file is not: bold or slanted by changing the outlines, as
/// text does when a family has no bold or italic face. A face that has the bold or italic itself
/// is not synthetic. Get one from [`TextRenderer::synthetic`](crate::text::TextRenderer::synthetic).
///
/// ```
/// use aurea_render::text::glyph::Synthetic;
///
/// assert!(Synthetic::default().is_none());
/// assert!(!Synthetic::new(true, false).is_none());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Synthetic {
    /// Outlines are emboldened and the advance grows by [`Self::strength`].
    pub bold: bool,
    /// Outlines are sheared by about 12 degrees.
    pub oblique: bool,
}

/// Shear of a synthetic oblique, as run over rise: tan 12 degrees.
pub(crate) const SHEAR: f32 = 0.2126;

impl Synthetic {
    /// Neither bold nor oblique.
    pub const NONE: Self = Self {
        bold: false,
        oblique: false,
    };

    /// A face made `bold` and `oblique` as given.
    pub const fn new(bold: bool, oblique: bool) -> Self {
        Self { bold, oblique }
    }

    /// Whether the face is drawn as its file is.
    pub const fn is_none(self) -> bool {
        !self.bold && !self.oblique
    }

    /// How much wider a bold glyph is than its original at `size` pixels, a 24th of the em; 0 when
    /// not bold. A bold glyph's advance grows by it, so measuring matches drawing.
    pub fn strength(self, size: f32) -> f32 {
        if self.bold { size / 24.0 } else { 0.0 }
    }
}

/// What a request asks of a face, for [`FaceData::synthetic_for`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Want {
    weight: u16,
    italic: bool,
    /// Whether the request set its own `wght`.
    own_weight: bool,
    /// Whether bold is never made up for it: the font or its family says so.
    no_bold: bool,
}

impl Want {
    pub(crate) fn of(font: FontRef) -> Self {
        Self {
            weight: font.weight.number(),
            italic: font.style == FontStyle::Italic,
            own_weight: font.variations.iter().any(|v| v.tag == *b"wght"),
            no_bold: !font.synthetic_bold || fonts::synthetic_bold_off(font.family),
        }
    }
}

/// A glyph of a face at a size, as a glyph cache key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    face: FaceId,
    glyph: u16,
    size_bits: u32,
}

impl GlyphKey {
    /// Key for `glyph` of `face` at `size`. Sizes that differ in any bit are different keys.
    ///
    /// ```
    /// use aurea_render::text::glyph::{FaceId, GlyphKey};
    ///
    /// let key = GlyphKey::new(FaceId(0), 36, 16.0);
    /// assert_eq!(key, GlyphKey::new(FaceId(0), 36, 16.0));
    /// assert_ne!(key, GlyphKey::new(FaceId(0), 36, 16.5));
    /// ```
    pub fn new(face: FaceId, glyph: u16, size: f32) -> Self {
        Self {
            face,
            glyph,
            size_bits: size.to_bits(),
        }
    }
}

/// A face's font file, at one position on its variable axes, for shaping and glyph outlines.
/// Get one from [`TextRenderer::face_data`](crate::text::TextRenderer::face_data).
pub struct FaceData {
    bytes: FontBytes,
    index: u32,
    font: Font,
    /// Where the face's character map is in `bytes`, and whether it is a symbol map.
    cmap: Option<(usize, bool)>,
    /// The heaviest weight the face has: its `OS/2` class, or its `wght` axis's top.
    weight: f32,
    /// Whether the face is italic or oblique itself.
    slanted: bool,
    synthetic: Synthetic,
}

impl FaceData {
    /// The face at `index` of the font file `bytes` (0 unless it is a collection) at `variations`,
    /// or `None` when it holds no font.
    ///
    /// ```
    /// use aurea_render::text::glyph::FaceData;
    /// use std::sync::Arc;
    ///
    /// let bytes = Arc::new(std::fs::read("fonts/Tuffy.ttf").expect("Tuffy"));
    /// let face = FaceData::new(bytes, 0, &[]).expect("a font");
    /// assert!(face.has_char('A'));
    /// assert!(face.units_per_em() > 0.0);
    /// ```
    pub fn new(bytes: FontBytes, index: u32, variations: &[FontVariation]) -> Option<Self> {
        let mut font = Font::new(Blob::from(bytes.clone()), index)?;
        if !variations.is_empty() {
            font = font
                .instance_builder()
                .variations(
                    variations
                        .iter()
                        .map(|v| Variation::new(Tag::new(&v.tag), v.value)),
                )
                .build();
        }
        let ours = OurFont::from_index((*bytes).as_ref(), index).ok();
        let cmap = ours
            .as_ref()
            .and_then(|f| f.cmap())
            .map(|c| (c.offset(), c.is_symbol()));
        let (weight, slanted) = ours.as_ref().map_or((400.0, false), |f| {
            let attributes = f.attributes();
            let axis = f.fvar().and_then(|fvar| fvar.axis(*b"wght"));
            (
                axis.map_or(attributes.weight, |a| a.max),
                attributes.style != Style::Normal,
            )
        });
        Some(Self {
            bytes,
            index,
            font,
            cmap,
            weight,
            slanted,
            synthetic: Synthetic::NONE,
        })
    }

    /// The face made bold or oblique as `synthetic` says, for a request its file does not meet.
    pub(crate) fn with_synthetic(mut self, synthetic: Synthetic) -> Self {
        self.synthetic = synthetic;
        self
    }

    /// What `want` needs of this face that its file lacks: bold when it asks for 600 or more and
    /// the face tops out 150 below it, unless it set its own `wght`; oblique when it asks for
    /// italic and the face is upright.
    pub(crate) fn synthetic_for(&self, want: Want) -> Synthetic {
        Synthetic {
            bold: !want.own_weight
                && !want.no_bold
                && want.weight >= 600
                && self.weight < f32::from(want.weight) - 150.0,
            oblique: want.italic && !self.slanted,
        }
    }

    /// Whether the face is drawn bold or oblique by changing its outlines.
    pub fn synthetic(&self) -> Synthetic {
        self.synthetic
    }

    /// Where on its axes the face is, normalized; empty at the defaults.
    pub fn coords(&self) -> &[NormalizedCoord] {
        self.font.normalized_coords()
    }

    pub(crate) fn advance_deltas(&self, glyphs: &[u32]) -> Vec<f32> {
        if self.coords().is_empty() {
            return Vec::new();
        }
        let Ok(font) = SkrifaFont::from_index(self.bytes(), self.index) else {
            return Vec::new();
        };
        if font.hvar().is_ok() {
            return Vec::new();
        }
        let varied = font.glyph_metrics(Size::unscaled(), self.coords());
        let plain = font.glyph_metrics(Size::unscaled(), LocationRef::default());
        glyphs
            .iter()
            .map(|&g| {
                let g = GlyphId::new(g);
                varied.advance_width(g).unwrap_or(0.0) - plain.advance_width(g).unwrap_or(0.0)
            })
            .collect()
    }

    /// The font file the face is in.
    pub fn bytes(&self) -> &[u8] {
        (*self.bytes).as_ref()
    }

    /// Which face of the file it is.
    pub fn index(&self) -> u32 {
        self.index
    }

    pub(crate) fn shaping_font(&self) -> &Font {
        &self.font
    }

    /// Whether the face itself has a glyph for `ch`, not a fallback.
    pub fn has_char(&self, ch: char) -> bool {
        self.glyph_index(ch) != 0
    }

    /// The face's glyph for `ch`, 0 when it has none.
    pub(crate) fn glyph_index(&self, ch: char) -> u16 {
        self.cmap
            .and_then(|(offset, symbol)| Cmap::at(self.bytes(), offset, symbol))
            .and_then(|cmap| cmap.map(ch))
            .unwrap_or(0)
    }

    /// The face's line gap, cap and x height, underline, and whether it is monospace, at `size`
    /// pixels; ascent and descent are left to the rasterizer, which measures with its own.
    pub(crate) fn metrics(&self, size: f32) -> FontMetrics {
        let Ok(font) = SkrifaFont::from_index(self.bytes(), self.index) else {
            return FontMetrics {
                underline_offset: size / 10.0,
                underline_thickness: (size / 14.0).max(1.0),
                ..FontMetrics::default()
            };
        };
        let m = font.metrics(Size::new(size), LocationRef::new(self.coords()));
        let underline = m.underline.unwrap_or(Decoration {
            offset: -size / 10.0,
            thickness: size / 14.0,
        });
        FontMetrics {
            ascent: m.ascent,
            descent: -m.descent,
            line_gap: m.leading.max(0.0),
            cap_height: m.cap_height,
            x_height: m.x_height,
            underline_offset: -underline.offset,
            underline_thickness: underline.thickness.max(f32::EPSILON),
            monospace: m.is_monospace,
        }
    }

    /// Design units per em, which glyph positions are in before scaling.
    pub fn units_per_em(&self) -> f32 {
        f32::from(self.font.units_per_em().max(1))
    }
}

/// One glyph's grayscale coverage, from
/// [`TextRenderer::glyph_coverage`](crate::text::TextRenderer::glyph_coverage).
/// No subpixel colour fringes, so it suits any background, scale or rotation.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct GlyphCoverage {
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
    /// X offset from the pen to the bitmap's left edge.
    pub left: i32,
    /// Y offset from the baseline to the bitmap's top edge, down positive.
    pub top: i32,
    /// One byte per pixel, row by row from the top.
    pub coverage: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(weight: u16, italic: bool) -> Want {
        Want {
            weight,
            italic,
            own_weight: false,
            no_bold: false,
        }
    }

    #[test]
    fn a_want_knows_the_fonts_flag_and_the_familys_setting() {
        use crate::types::{Font, FontWeight};
        let _alone = fonts::TEST_GUARD.write();
        let font = Font::new("Zz Plain Family", 16.0).weight(FontWeight::Bold);
        let no_bold = |font: &Font| Want::of(font.into()).no_bold;
        assert!(!no_bold(&font));
        assert!(no_bold(&font.clone().synthetic_bold(false)));
        fonts::set_synthetic_bold("zz plain family", false);
        assert!(no_bold(&font));
        fonts::set_synthetic_bold("Zz Plain Family", true);
        assert!(!no_bold(&font));
    }

    #[test]
    fn bold_and_italic_are_made_only_where_the_face_is_far_from_them() {
        let bytes = Arc::new(include_bytes!("../../fonts/Tuffy.ttf").to_vec());
        let mut face = FaceData::new(bytes, 0, &[]).expect("Tuffy");
        face.weight = 400.0;
        face.slanted = false;
        assert!(face.synthetic_for(want(700, false)).bold);
        assert!(face.synthetic_for(want(600, false)).bold);
        assert!(!face.synthetic_for(want(500, false)).bold, "not asked for");
        assert!(!face.synthetic_for(want(400, false)).bold);
        assert!(face.synthetic_for(want(400, true)).oblique);
        face.weight = 700.0;
        face.slanted = true;
        assert!(
            !face.synthetic_for(want(700, true)).bold,
            "a bold face is bold"
        );
        assert!(
            !face.synthetic_for(want(700, true)).oblique,
            "an italic face is slanted"
        );
        face.weight = 500.0;
        assert!(!face.synthetic_for(want(600, false)).bold, "near enough");
        face.weight = 400.0;
        let own = Want {
            own_weight: true,
            ..want(700, false)
        };
        assert!(
            !face.synthetic_for(own).bold,
            "the request set its own weight"
        );
    }

    #[test]
    fn turning_bold_synthesis_off_leaves_italic_alone() {
        let bytes = Arc::new(include_bytes!("../../fonts/Tuffy.ttf").to_vec());
        let mut face = FaceData::new(bytes, 0, &[]).expect("Tuffy");
        (face.weight, face.slanted) = (400.0, false);
        let plain = Want {
            no_bold: true,
            ..want(700, true)
        };
        let made = face.synthetic_for(plain);
        assert!(!made.bold, "the request turned bold synthesis off");
        assert!(made.oblique, "italic is another matter");
    }
}
