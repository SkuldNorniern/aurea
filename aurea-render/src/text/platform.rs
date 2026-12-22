//! [`TextRenderer`]: shapes, measures and lays out text, and makes glyph masks and outlines from
//! the platform's rasterizer.

mod cache;
mod mask;

use crate::text::color::{ColorGlyph, color_glyph, draws_picture};
use crate::text::file_backend::FontFileRasterizer;
use crate::text::glyph::{FaceData, FaceId, GlyphCoverage, GlyphKey, Synthetic};
use crate::text::layout::{
    LayoutOptions, TextLayout, layout_runs, layout_text, normalize_runs, owned,
};
use crate::text::outline::glyph_outline;
use crate::text::shape::{ShapedGlyph, ShapedText, shape_line};
use crate::text::system::native_rasterizer;
use crate::text::{
    CacheKind, GLYPH_BYTES, GLYPH_CAP, LAYOUT_BYTES, LruCache, MASK_BYTES, SHAPED_BYTES, budget,
    layout_bytes, shared,
};
use crate::types::{
    Font, FontFeature, FontMetrics, FontStyle, FontVariation, FontWeight, GlyphMask, TextMetrics,
};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_foundation::AureaResult;
use aurea_foundation::FastHasher;
use aurea_foundation::sync::{Mutex, PoisonError};
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::image::Image;
use cache::{Ident, Memo, Mode};
use core::hash::{Hash, Hasher};
use core::mem::size_of;
use core::ops::Range;
#[cfg(feature = "std")]
use std::path::PathBuf;

/// A [`Font`] borrowed for one text call, so the call copies nothing. Make one with
/// `(&font).into()`, or [`FontRef::with_size`] for another size.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct FontRef<'a> {
    /// Font family name.
    pub family: &'a str,
    /// Font size in pixels.
    pub size: f32,
    /// Font weight.
    pub weight: FontWeight,
    /// Font style.
    pub style: FontStyle,
    /// OpenType feature settings.
    pub features: &'a [FontFeature],
    /// Variable font axis settings.
    pub variations: &'a [FontVariation],
    /// Whether the text runs vertically.
    pub vertical: bool,
    /// Whether a missing bold may be made by widening the outlines.
    pub synthetic_bold: bool,
}

impl<'a> FontRef<'a> {
    /// Borrows `font` with `size` in place of its own, e.g. scaled to the display.
    ///
    /// ```
    /// use aurea_render::text::{FontRef, font::Font};
    ///
    /// let font = Font::new("", 16.0);
    /// let scaled = FontRef::with_size(&font, 32.0);
    /// assert_eq!(scaled.size, 32.0);
    /// ```
    pub fn with_size(font: &'a Font, size: f32) -> Self {
        Self {
            family: font.family.trim(),
            size,
            weight: font.weight,
            style: font.style,
            features: &font.features,
            variations: &font.variations,
            vertical: font.vertical,
            synthetic_bold: font.synthetic_bold,
        }
    }

    pub(crate) fn variation_hash(&self) -> u64 {
        variation_hash(self.variations)
    }
}

impl<'a> From<&'a Font> for FontRef<'a> {
    fn from(font: &'a Font) -> Self {
        Self::with_size(font, font.size)
    }
}

pub(crate) fn variation_hash(variations: &[FontVariation]) -> u64 {
    let mut hasher = FastHasher::default();
    for v in variations {
        v.tag.hash(&mut hasher);
        v.value.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

/// A single glyph rasterized to device-resolution RGB subpixel coverage.
#[derive(Clone)]
#[non_exhaustive]
pub struct SubpixelGlyph {
    /// Bitmap width in device pixels.
    pub width: u32,
    /// Bitmap height in device pixels.
    pub height: u32,
    /// X offset from the pen origin to the bitmap's left edge.
    pub left: i32,
    /// Y offset from the baseline to the bitmap's top edge (down = positive).
    pub top: i32,
    /// Subpixel coverage, `width * height * 3` bytes in R, G, B order.
    pub coverage: Vec<u8>,
}

/// A glyph of a run drawn from a picture, such as an emoji.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PlacedColorGlyph {
    /// The picture.
    pub image: Image,
    /// Where it goes, in pixels from the run's pen start on the baseline (its top left, for
    /// vertical text).
    pub rect: Rect,
}

/// A run's mask, the ascent above its top edge, and the pad around its ink.
type RunMask = (GlyphMask, f32, f32);
/// A turned run's image, its ascent and pad.
pub type InkRun = (Image, f32, f32);

/// The text backend: faces, glyph bitmaps and metrics. [`get_platform_rasterizer`] gives the
/// platform's one, and [`shape_text`](crate::text::shape_text) takes any.
///
/// An app may implement it for its own backend: a method added later comes with a default.
pub trait PlatformTextRasterizer: Send + Sync {
    /// The face for `font`: its family in its weight and style when registered or installed, else
    /// the first installed fallback.
    fn face(&self, font: FontRef) -> AureaResult<FaceId>;

    /// The face that draws `ch` in `font`: `primary` when it has the glyph, else a registered font
    /// that does, else the first fallback that does, else `primary`.
    fn face_for_char(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId;

    /// The face that draws `ch` as an emoji picture, as a U+FE0F after it asks: a color font's
    /// when there is one. By default [`Self::face_for_char`].
    fn face_for_emoji(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        self.face_for_char(font, primary, ch)
    }

    /// The face that draws `ch` as text, as a U+FE0E after it asks: one without colour pictures
    /// when there is one. By default [`Self::face_for_char`].
    fn face_for_text(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        self.face_for_char(font, primary, ch)
    }

    /// The font file `face` is read from and which of its faces it is, or `None` for a font
    /// registered from bytes or the built-in one. By default `None`.
    #[cfg(feature = "std")]
    fn face_file(&self, face: FaceId) -> Option<(PathBuf, u32)> {
        let _ = face;
        None
    }

    /// The face's font file, for shaping and outlines.
    fn face_data(&self, face: FaceId) -> AureaResult<Arc<FaceData>>;

    /// The face's ascent and descent at `size`, both positive.
    fn face_metrics(&self, face: FaceId, size: f32) -> (f32, f32);

    /// `glyph` of `face` at `size` as hinted RGB subpixel coverage (cached).
    fn rasterize_subpixel(
        &self,
        face: FaceId,
        glyph: u16,
        size: f32,
    ) -> AureaResult<Arc<SubpixelGlyph>>;

    /// The family names installed on the system, sorted.
    fn system_families(&self) -> Vec<String>;

    /// Whether `face` keeps its glyphs as color pictures, as emoji fonts do.
    fn draws_in_color(&self, face: FaceId) -> bool {
        let _ = face;
        false
    }

    /// `glyph` of `face` at `size` as grayscale coverage.
    fn rasterize_gray(&self, face: FaceId, glyph: u16, size: f32) -> AureaResult<GlyphCoverage> {
        let g = self.rasterize_subpixel(face, glyph, size)?;
        Ok(GlyphCoverage {
            width: g.width,
            height: g.height,
            left: g.left,
            top: g.top,
            coverage: g
                .coverage
                .as_chunks::<3>()
                .0
                .iter()
                .map(|[r, g, b]| {
                    let sum = u16::from(*r) + u16::from(*g) + u16::from(*b);
                    u8::try_from(sum / 3).unwrap_or(u8::MAX)
                })
                .collect(),
        })
    }
}

/// The platform's text rasterizer: the native one where there is one (Windows, with the
/// `system-fonts` feature), else one that reads font files. [`TextRenderer::new`] uses it.
///
/// ```
/// use aurea_render::text::{PlatformTextRasterizer, font::Font, get_platform_rasterizer};
///
/// let raster = get_platform_rasterizer();
/// let font = Font::new("", 16.0);
/// let face = raster.face((&font).into())?;
/// let (ascent, descent) = raster.face_metrics(face, 16.0);
/// assert!(ascent > 0.0 && descent > 0.0);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn get_platform_rasterizer() -> Box<dyn PlatformTextRasterizer> {
    if let Some(native) = native_rasterizer() {
        return native;
    }
    Box::new(FontFileRasterizer::new())
}

/// Paragraphs kept in the layout cache before the oldest go.
const LAYOUT_CAP: usize = 256;
/// Runs kept in the shape and mask caches before the oldest go.
const RUN_CAP: usize = 512;

/// Shapes, measures and lays out text, and makes glyph masks and outlines from a platform
/// backend. Keeps caches of what it made, bounded by
/// [`TextCacheLimits`](crate::text::TextCacheLimits).
///
/// ```no_run
/// use aurea_render::text::{font::Font, TextRenderer};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("Sans", 16.0);
/// let metrics = renderer.measure_text("Hello", (&font).into())?;
/// assert!(metrics.width >= 0.0);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub struct TextRenderer {
    rasterizer: Box<dyn PlatformTextRasterizer>,
    shaped: Memo<Arc<ShapedText>>,
    masks: Memo<RunMask>,
    inks: Memo<InkRun>,
    colors: Memo<Arc<[PlacedColorGlyph]>>,
    /// Each glyph's picture, or `None` for one drawn from its outline.
    color_glyphs: Arc<Mutex<LruCache<GlyphKey, Option<Arc<ColorGlyph>>>>>,
    layouts: Memo<TextLayout>,
}

fn run_mode(rtl: Option<bool>, spacing: f32) -> Mode {
    if spacing == 0.0 {
        Mode::Run(rtl)
    } else {
        Mode::Tracked(rtl, spacing.to_bits())
    }
}

impl TextRenderer {
    /// A renderer over the platform's rasterizer. Its caches only help while it lives, so keep
    /// one and reuse it.
    pub fn new() -> Self {
        Self::with_rasterizer(get_platform_rasterizer())
    }

    pub(crate) fn with_rasterizer(rasterizer: Box<dyn PlatformTextRasterizer>) -> Self {
        Self {
            rasterizer,
            shaped: Memo::keeping_recent(CacheKind::Shape, RUN_CAP, SHAPED_BYTES),
            masks: Memo::keeping_recent(CacheKind::Mask, RUN_CAP, MASK_BYTES),
            inks: Memo::keeping_recent(CacheKind::Mask, RUN_CAP, MASK_BYTES),
            colors: Memo::keeping_recent(CacheKind::Mask, RUN_CAP, MASK_BYTES),
            color_glyphs: shared(
                CacheKind::Glyph,
                LruCache::with_budget(GLYPH_CAP, budget(CacheKind::Glyph, GLYPH_BYTES)),
            ),
            layouts: Memo::new(CacheKind::Layout, LAYOUT_CAP, LAYOUT_BYTES),
        }
    }

    /// `text` in `font` as one shaped line: glyph ids, the faces that draw them (fallbacks
    /// included), clusters and positions. Cached, so a repeat call is a lookup.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// let shaped = renderer.shape("abc", (&font).into())?;
    /// let clusters: Vec<usize> = shaped.glyphs.iter().map(|g| g.cluster).collect();
    /// assert_eq!(clusters, [0, 1, 2]);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn shape(&self, text: &str, font: FontRef) -> AureaResult<Arc<ShapedText>> {
        self.shape_directed(text, font, None)
    }

    /// As [`Self::shape`], for a line of a paragraph read right to left when `rtl`, or found from
    /// the text when `None`.
    pub fn shape_directed(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
    ) -> AureaResult<Arc<ShapedText>> {
        let id = Ident::new(text, font, Mode::Run(rtl));
        if let Some(hit) = self.shaped.get(id, text) {
            return Ok(hit);
        }
        let shaped = Arc::new(shape_line(text, font, rtl, self.rasterizer.as_ref())?);
        let bytes = shaped.glyphs.len() * size_of::<ShapedGlyph>();
        self.shaped.put(id, text, shaped.clone(), bytes);
        Ok(shaped)
    }

    /// As [`Self::shape_directed`], with `spacing` after each cluster but the last, as a layout
    /// with that `letter_spacing` shapes its lines.
    pub fn shape_tracked(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
        spacing: f32,
    ) -> AureaResult<Arc<ShapedText>> {
        if spacing == 0.0 {
            return self.shape_directed(text, font, rtl);
        }
        let id = Ident::new(text, font, Mode::Tracked(rtl, spacing.to_bits()));
        if let Some(hit) = self.shaped.get(id, text) {
            return Ok(hit);
        }
        let shaped = Arc::new(self.shape_directed(text, font, rtl)?.tracked(spacing));
        let bytes = shaped.glyphs.len() * size_of::<ShapedGlyph>();
        self.shaped.put(id, text, shaped.clone(), bytes);
        Ok(shaped)
    }

    /// `text` drawn into an RGB subpixel coverage mask. Returns the mask, the font's ascent (0
    /// for vertical text) and the pad (3 pixels) left around the ink. The baseline sits the
    /// ascent plus the pad below the mask's top edge.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// let (mask, ascent, _pad) = renderer.render_text_subpixel("Hi", (&font).into())?;
    /// assert!(ascent > 0.0);
    /// assert!(mask.coverage.iter().any(|&c| c > 0));
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn render_text_subpixel(
        &self,
        text: &str,
        font: FontRef,
    ) -> AureaResult<(GlyphMask, f32, f32)> {
        self.render_text_directed(text, font, None)
    }

    /// As [`Self::render_text_subpixel`], for a line of a paragraph read right to left when `rtl`,
    /// or found from the text when `None`.
    pub fn render_text_directed(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
    ) -> AureaResult<(GlyphMask, f32, f32)> {
        self.render_text_tracked(text, font, rtl, 0.0)
    }

    /// As [`Self::render_text_directed`], with letter `spacing` as in [`Self::shape_tracked`].
    pub fn render_text_tracked(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
        spacing: f32,
    ) -> AureaResult<(GlyphMask, f32, f32)> {
        let id = Ident::new(text, font, run_mode(rtl, spacing));
        if let Some(hit) = self.masks.get(id, text) {
            return Ok(hit);
        }
        let shaped = self.shape_tracked(text, font, rtl, spacing)?;
        let run = mask::draw_run(self.rasterizer.as_ref(), &shaped)?;
        self.masks.put(id, text, run.clone(), run.0.coverage.len());
        Ok(run)
    }

    /// As [`TextRenderer::render_text_tracked`], as an image of `rgb` whose alpha is the mask's
    /// strongest subpixel channel, for drawing under a turn where the stripes don't line up. Cached
    /// per colour.
    pub fn render_text_ink(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
        spacing: f32,
        rgb: [u8; 3],
    ) -> AureaResult<InkRun> {
        let packed = u32::from(rgb[0]) << 16 | u32::from(rgb[1]) << 8 | u32::from(rgb[2]);
        let id = Ident::new(text, font, Mode::Ink(rtl, spacing.to_bits(), packed));
        if let Some(hit) = self.inks.get(id, text) {
            return Ok(hit);
        }
        let (mask, ascent, pad) = self.render_text_tracked(text, font, rtl, spacing)?;
        let mut data = Vec::with_capacity(mask.coverage.len() / 3 * 4);
        for px in mask.coverage.as_chunks::<3>().0 {
            data.extend_from_slice(&[rgb[0], rgb[1], rgb[2], px[0].max(px[1]).max(px[2])]);
        }
        // a run of pictures only leaves a blank mask; no image for it
        let blank = mask.coverage.iter().all(|&c| c == 0);
        let image = if blank {
            Image::new(0, 0, Vec::new())
        } else {
            Image::new(mask.width, mask.height, data)
        };
        let run = (image, ascent, pad);
        self.inks
            .put(id, text, run.clone(), mask.coverage.len() / 3 * 4);
        Ok(run)
    }

    /// The glyphs of `text` drawn from pictures, such as emoji, which its mask leaves out.
    /// Cached like the mask.
    pub fn color_glyphs_directed(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
    ) -> AureaResult<Arc<[PlacedColorGlyph]>> {
        self.color_glyphs_tracked(text, font, rtl, 0.0)
    }

    /// As [`Self::color_glyphs_directed`], with letter `spacing` as in [`Self::shape_tracked`].
    pub fn color_glyphs_tracked(
        &self,
        text: &str,
        font: FontRef,
        rtl: Option<bool>,
        spacing: f32,
    ) -> AureaResult<Arc<[PlacedColorGlyph]>> {
        let id = Ident::new(text, font, run_mode(rtl, spacing));
        if let Some(hit) = self.colors.get(id, text) {
            return Ok(hit);
        }
        let shaped = self.shape_tracked(text, font, rtl, spacing)?;
        let mut placed = Vec::new();
        for (pen, glyph) in shaped.pen_positions() {
            let Some(c) = self.color_glyph(glyph.face, glyph.id, shaped.size)? else {
                continue;
            };
            let (x, y) = if shaped.vertical {
                (
                    shaped.size / 2.0 + glyph.offset_x - c.width / 2.0,
                    pen + glyph.offset_y,
                )
            } else {
                (pen + glyph.offset_x + c.left, glyph.offset_y - c.top)
            };
            placed.push(PlacedColorGlyph {
                image: c.image.clone(),
                rect: Rect::new(x, y, c.width, c.height),
            });
        }
        let placed: Arc<[PlacedColorGlyph]> = placed.into();
        let bytes = placed.len() * size_of::<PlacedColorGlyph>();
        self.colors.put(id, text, placed.clone(), bytes);
        Ok(placed)
    }

    /// Whether `glyph` of `face` is drawn as a color picture, and not from its outline.
    pub(crate) fn draws_picture(&self, face: FaceId, glyph: u16) -> AureaResult<bool> {
        draws_picture(self.rasterizer.as_ref(), face, glyph)
    }

    /// `glyph`'s picture at `size`, when its face keeps one.
    fn color_glyph(
        &self,
        face: FaceId,
        glyph: u16,
        size: f32,
    ) -> AureaResult<Option<Arc<ColorGlyph>>> {
        let key = GlyphKey::new(face, glyph, size);
        let lock = || {
            self.color_glyphs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(hit) = lock().get(&key) {
            return Ok(hit.clone());
        }
        let found =
            color_glyph(self.rasterizer.face_data(face)?.as_ref(), glyph, size).map(Arc::new);
        let bytes = found.as_ref().map_or(0, |c| c.image.data.len());
        lock().insert_sized(key, found.clone(), bytes);
        Ok(found)
    }

    /// `font`'s own metrics at its size; ascent and descent are the ones text measures with.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// let metrics = renderer.font_metrics((&font).into())?;
    /// assert!(metrics.ascent > 0.0 && metrics.descent > 0.0);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn font_metrics(&self, font: FontRef) -> AureaResult<FontMetrics> {
        let face = self.rasterizer.face(font)?;
        let (ascent, descent) = self.rasterizer.face_metrics(face, font.size);
        let metrics = self.rasterizer.face_data(face)?.metrics(font.size);
        Ok(FontMetrics {
            ascent,
            descent,
            ..metrics
        })
    }

    /// Whether `font`'s own face draws `ch`; when not, text falls back to another face for it.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// assert!(renderer.font_covers((&font).into(), 'A')?);
    /// assert!(!renderer.font_covers((&font).into(), '\u{10FFFD}')?);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn font_covers(&self, font: FontRef, ch: char) -> AureaResult<bool> {
        let face = self.rasterizer.face(font)?;
        Ok(self.rasterizer.face_data(face)?.has_char(ch))
    }

    /// Measure text dimensions, from the same shaping drawing uses. See [`TextMetrics`].
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// let metrics = renderer.measure_text("Hello", (&font).into())?;
    /// assert!(metrics.width > 0.0);
    /// assert_eq!(metrics.advance, metrics.width);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn measure_text(&self, text: &str, font: FontRef) -> AureaResult<TextMetrics> {
        let shaped = self.shape(text, font)?;
        if shaped.vertical {
            return Ok(TextMetrics {
                width: shaped.size,
                height: shaped.width,
                ascent: 0.0,
                descent: 0.0,
                advance: shaped.width,
            });
        }
        Ok(TextMetrics {
            width: shaped.width,
            height: (shaped.ascent + shaped.descent).max(0.0),
            ascent: shaped.ascent,
            descent: shaped.descent,
            advance: shaped.width,
        })
    }

    /// `text` laid out in lines by `options`: a newline always ends a line, and `max_width` wraps
    /// the rest. Cached.
    ///
    /// ```no_run
    /// use aurea_render::Point;
    /// use aurea_render::text::{font::Font, LayoutOptions, TextRenderer};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("Sans", 16.0);
    /// let options = LayoutOptions::default().max_width(Some(200.0));
    /// let layout = renderer.layout("Hello world", (&font).into(), options)?;
    /// let caret = layout.caret(6);
    /// let index = layout.hit(Point::new(caret.x, caret.y));
    /// assert!(index <= 11);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn layout(
        &self,
        text: &str,
        font: FontRef,
        options: LayoutOptions,
    ) -> AureaResult<TextLayout> {
        let mode = Mode::Layout {
            max_width: options.max_width.map(f32::to_bits),
            align: options.align,
            line_height: options.line_height.to_bits(),
            word_break: options.word_break,
            letter_spacing: options.letter_spacing.to_bits(),
            runs: 0,
        };
        let id = Ident::new(text, font, mode);
        if let Some(hit) = self.layouts.get(id, text) {
            return Ok(hit);
        }
        let layout = layout_text(text, font, options, self)?;
        self.layouts
            .put(id, text, layout.clone(), layout_bytes(&layout));
        Ok(layout)
    }

    /// `text` laid out as one paragraph set in several fonts: each of `runs` is a byte range with
    /// its font, and together they cover the text in order, on character boundaries. Lines wrap
    /// across runs and each is as tall as its tallest run. A bad cover is an error. Cached by
    /// text, runs and options.
    ///
    /// ```
    /// use aurea_render::text::{LayoutOptions, TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let (small, big) = (Font::new("", 12.0), Font::new("", 24.0));
    /// let runs = [(0..3, (&small).into()), (3..5, (&big).into())];
    /// let layout = renderer.layout_runs("abcde", &runs, LayoutOptions::default())?;
    /// assert_eq!(layout.lines.len(), 1);
    /// assert_eq!(layout.lines[0].pieces.len(), 2);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn layout_runs(
        &self,
        text: &str,
        runs: &[(Range<usize>, FontRef)],
        options: LayoutOptions,
    ) -> AureaResult<TextLayout> {
        let runs = normalize_runs(text, runs)?;
        if let [(_, font)] = runs[..] {
            // one font: lines without pieces, drawn in the run's font
            let mut layout = self.layout(text, font, options)?;
            layout.fonts = Arc::from([owned(font)]);
            return Ok(layout);
        }
        let mode = Mode::Layout {
            max_width: options.max_width.map(f32::to_bits),
            align: options.align,
            line_height: options.line_height.to_bits(),
            word_break: options.word_break,
            letter_spacing: options.letter_spacing.to_bits(),
            runs: cache::runs_hash(&runs),
        };
        let id = Ident::new(text, runs[0].1, mode);
        if let Some(hit) = self.layouts.get(id, text) {
            return Ok(hit);
        }
        let layout = layout_runs(text, &runs, options, self)?;
        self.layouts
            .put(id, text, layout.clone(), layout_bytes(&layout));
        Ok(layout)
    }

    /// A glyph's grayscale coverage at `size`, for apps that composite text themselves. `face`
    /// and `glyph` come from a [`ShapedGlyph`].
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 24.0);
    /// let glyph = renderer.shape("A", (&font).into())?.glyphs[0];
    /// let coverage = renderer.glyph_coverage(glyph.face, glyph.id, 24.0)?;
    /// assert_eq!(coverage.coverage.len(), (coverage.width * coverage.height) as usize);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn glyph_coverage(
        &self,
        face: FaceId,
        glyph: u16,
        size: f32,
    ) -> AureaResult<GlyphCoverage> {
        self.rasterizer.rasterize_gray(face, glyph, size)
    }

    /// The rows a glyph paints as visible ink at `size`: the first, down from the baseline, and how
    /// many. Text draws from subpixel coverage, whose rows can sit apart from
    /// [`Self::glyph_coverage`]'s. `None` for a glyph with no ink.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 24.0);
    /// let shaped = renderer.shape("A ", (&font).into())?;
    /// let (letter, space) = (shaped.glyphs[0], shaped.glyphs[1]);
    /// assert!(renderer.glyph_ink_rows(letter.face, letter.id, 24.0)?.is_some());
    /// assert!(renderer.glyph_ink_rows(space.face, space.id, 24.0)?.is_none());
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn glyph_ink_rows(
        &self,
        face: FaceId,
        glyph: u16,
        size: f32,
    ) -> AureaResult<Option<(i32, u32)>> {
        let g = self.rasterizer.rasterize_subpixel(face, glyph, size)?;
        let Some((first, rows)) = mask::ink_rows(&g.coverage, g.width) else {
            return Ok(None);
        };
        Ok(Some((g.top + first, rows)))
    }

    /// A glyph's outline at `size` pixels, pen at the origin on the baseline with y down; `None`
    /// when it has none, as a space does.
    ///
    /// ```no_run
    /// use aurea_render::text::{font::Font, TextRenderer};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("Sans", 48.0);
    /// let shaped = renderer.shape("O", (&font).into())?;
    /// let glyph = shaped.glyphs[0];
    /// let outline = renderer.glyph_outline(glyph.face, glyph.id, font.size)?;
    /// assert!(outline.is_some());
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn glyph_outline(&self, face: FaceId, glyph: u16, size: f32) -> AureaResult<Option<Path>> {
        Ok(glyph_outline(
            &*self.rasterizer.face_data(face)?,
            glyph,
            size,
        ))
    }

    /// The font file behind a face, for apps with their own shaping or outlines.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// let face = renderer.shape("A", (&font).into())?.glyphs[0].face;
    /// assert!(renderer.face_data(face)?.has_char('A'));
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn face_data(&self, face: FaceId) -> AureaResult<Arc<FaceData>> {
        self.rasterizer.face_data(face)
    }

    /// What `face` is made of that its file lacks: set when text asked for a bold or italic the
    /// family has no face for, so it is drawn by emboldening or slanting the regular outlines.
    /// Glyph masks, outlines and advances already include it.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// let face = renderer.shape("A", (&font).into())?.glyphs[0].face;
    /// assert!(renderer.synthetic(face)?.is_none());
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn synthetic(&self, face: FaceId) -> AureaResult<Synthetic> {
        Ok(self.rasterizer.face_data(face)?.synthetic())
    }

    /// What `font`'s own face is made of, without drawing: bold when it asks for a weight the
    /// family has no face near, oblique when it asks for italic and the family has none.
    ///
    /// ```
    /// use aurea_render::text::{TextRenderer, font::Font};
    ///
    /// let renderer = TextRenderer::new();
    /// let font = Font::new("", 16.0);
    /// assert!(renderer.font_synthetic((&font).into())?.is_none());
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn font_synthetic(&self, font: FontRef) -> AureaResult<Synthetic> {
        let face = self.rasterizer.face(font)?;
        self.synthetic(face)
    }

    /// What any face of `shaped` is made of: bold if some glyph is, oblique if some glyph is. A
    /// run that falls back to other faces can mix; ask [`Self::synthetic`] per glyph then.
    pub fn synthetic_of(&self, shaped: &ShapedText) -> AureaResult<Synthetic> {
        let mut out = Synthetic::NONE;
        let mut last = None;
        for glyph in &shaped.glyphs {
            if last.replace(glyph.face) == Some(glyph.face) {
                continue;
            }
            let s = self.synthetic(glyph.face)?;
            out = Synthetic::new(out.bold || s.bold, out.oblique || s.oblique);
        }
        Ok(out)
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::text::{cache_stats, fonts};

    #[test]
    fn an_emoji_draws_from_a_color_font_in_its_place() {
        let _still = fonts::TEST_GUARD.read();
        let renderer = TextRenderer::new();
        let font = Font::new("", 32.0);
        let shaped = renderer.shape("a😀", (&font).into()).expect("shaped");
        let emoji = &shaped.glyphs[1];
        if !renderer.rasterizer.draws_in_color(emoji.face) {
            eprintln!("no color emoji font here; skipped");
            return;
        }
        let placed = renderer
            .color_glyphs_directed("a😀", (&font).into(), None)
            .expect("color glyphs");
        assert_eq!(placed.len(), 1);
        let rect = placed[0].rect;
        // within the emoji's own advance after the a, about an em wide, on or below the baseline
        let (pen, advance) = (shaped.glyphs[0].advance, shaped.glyphs[1].advance);
        assert!(
            rect.x >= pen - 1.0 && rect.right() <= pen + advance + 1.0,
            "{rect:?}"
        );
        assert!((24.0..48.0).contains(&rect.width), "{rect:?}");
        assert!(rect.y < 0.0 && rect.y + rect.height >= 0.0, "{rect:?}");
        let pixels = placed[0].image.data.as_ref();
        let colored = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|[r, _, b, a]| *a > 200 && r.abs_diff(*b) > 60);
        assert!(colored, "no colored pixel");
    }

    #[test]
    fn a_variation_selector_asks_for_the_color_emoji() {
        let _still = fonts::TEST_GUARD.read();
        let renderer = TextRenderer::new();
        let font = Font::new("", 32.0);
        let face = |text| renderer.shape(text, (&font).into()).expect("shaped").glyphs[0].face;
        if !renderer.rasterizer.draws_in_color(face("😀")) {
            eprintln!("no color emoji font here; skipped");
            return;
        }
        assert!(renderer.rasterizer.draws_in_color(face("❤\u{FE0F}")));
        let placed = renderer
            .color_glyphs_directed("❤\u{FE0F}", (&font).into(), None)
            .expect("color glyphs");
        assert_eq!(placed.len(), 1, "one picture");
        let keycap = renderer
            .color_glyphs_directed("1\u{FE0F}\u{20E3}", (&font).into(), None)
            .expect("color glyphs");
        assert_eq!(keycap.len(), 1, "a keycap is one picture");
        // an emoji by default, drawn as text when U+FE0E asks and the text face has it
        let text = renderer.rasterizer.face_data(face("a")).expect("face");
        if text.has_char('☔') {
            assert!(renderer.rasterizer.draws_in_color(face("☔")));
            assert!(!renderer.rasterizer.draws_in_color(face("☔\u{FE0E}")));
        }
    }

    #[test]
    fn a_skin_tone_or_a_joiner_keeps_an_emoji_in_one_font() {
        let _still = fonts::TEST_GUARD.read();
        let renderer = TextRenderer::new();
        let font = Font::new("", 32.0);
        let faces = |text| -> Vec<FaceId> {
            let shaped = renderer.shape(text, (&font).into()).expect("shaped");
            shaped.glyphs.iter().map(|g| g.face).collect()
        };
        let color = faces("😀")[0];
        if !renderer.rasterizer.draws_in_color(color) {
            eprintln!("no color emoji font here; skipped");
            return;
        }
        for text in ["☝🏽", "✌🏽", "✍🏽", "🤷\u{200D}♂", "❤\u{200D}🔥"] {
            assert!(faces(text).iter().all(|&face| face == color), "{text}");
        }
    }

    #[test]
    fn a_mask_too_big_to_make_has_no_size() {
        assert_eq!(mask::mask_bytes(100, 20), Some(6000));
        assert_eq!(mask::mask_bytes(9000, 9000), Some(243_000_000));
        assert_eq!(mask::mask_bytes(20_000, 20_000), None);
        assert_eq!(mask::mask_bytes(u32::MAX, u32::MAX), None);
    }

    fn font(family: &str) -> Font {
        Font::new(family, 24.0)
    }

    #[test]
    fn same_key_different_text_or_font_is_a_miss() {
        let f = font("");
        let id = Ident::new("abc", (&f).into(), Mode::Run(None));
        let memo = Memo::new(CacheKind::Shape, 8, SHAPED_BYTES);
        memo.put(id, "abc", 1u32, 0);
        assert_eq!(memo.get(id, "abc"), Some(1));
        assert_eq!(memo.get(id, "abd"), None);
        let other_font = Ident {
            font: id.font ^ 1,
            ..id
        };
        assert_eq!(memo.get(other_font, "abc"), None);
    }

    #[test]
    fn fonts_say_their_metrics_and_what_they_cover() {
        let r = TextRenderer::new();
        let f = font("");
        let m = r.font_metrics((&f).into()).expect("metrics");
        let measured = r.measure_text("Hello", (&f).into()).expect("measure");
        assert_eq!((m.ascent, m.descent), (measured.ascent, measured.descent));
        assert!(m.line_gap >= 0.0 && m.underline_thickness > 0.0 && m.underline_offset > 0.0);
        assert!(r.font_covers((&f).into(), 'A').expect("covers"));
        assert!(!r.font_covers((&f).into(), '\u{10FFFD}').expect("covers"));
        #[cfg(all(windows, feature = "system-fonts"))]
        {
            // 350 of 2048 units, which terminals add to every row.
            let m = r
                .font_metrics((&font("Consolas")).into())
                .expect("consolas");
            assert!((m.line_gap - 24.0 * 350.0 / 2048.0).abs() < 0.01, "{m:?}");
            assert!(m.monospace);
        }
    }

    #[test]
    fn subpixel_glyphs_have_rgb_stride() {
        let r = TextRenderer::new();
        let f = font("");
        let shaped = r.shape("A", (&f).into()).expect("shape");
        let g = shaped.glyphs[0];
        let sub = r
            .rasterizer
            .rasterize_subpixel(g.face, g.id, 24.0)
            .expect("rasterize");
        assert_eq!(sub.coverage.len(), (sub.width * sub.height * 3) as usize);
        let gray = r.glyph_coverage(g.face, g.id, 24.0).expect("gray");
        assert_eq!(gray.coverage.len(), (gray.width * gray.height) as usize);
        assert!(gray.coverage.iter().any(|&c| c > 0));
    }

    #[test]
    fn text_shapes_to_one_glyph_per_letter_with_clusters() {
        let r = TextRenderer::new();
        let f = font("");
        let shaped = r.shape("abc", (&f).into()).expect("shape");
        let clusters: Vec<usize> = shaped.glyphs.iter().map(|g| g.cluster).collect();
        assert_eq!(clusters, [0, 1, 2]);
        assert!(shaped.glyphs.iter().all(|g| g.id != 0 && g.advance > 0.0));
        assert_eq!(
            r.measure_text("abc", (&f).into()).expect("measure").width,
            shaped.width
        );
    }

    #[test]
    fn combining_marks_cost_no_advance() {
        let r = TextRenderer::new();
        let f = font("");
        let plain = r.measure_text("e", (&f).into()).expect("measure").width;
        let accented = r
            .measure_text("e\u{0301}", (&f).into())
            .expect("measure")
            .width;
        assert!((accented - plain).abs() < 0.5, "{accented} vs {plain}");
    }

    #[test]
    fn mixed_latin_and_hangul_use_two_faces() {
        let r = TextRenderer::new();
        let f = font("");
        let shaped = r.shape("A가", (&f).into()).expect("shape");
        let (latin, hangul) = (shaped.glyphs[0], shaped.glyphs[1]);
        assert_eq!(hangul.cluster, 1);
        if hangul.id != 0 {
            assert_ne!(latin.face, hangul.face, "the UI font has no Hangul");
            let (mask, _, _) = r.render_text_subpixel("A가", (&f).into()).expect("mask");
            assert!(mask.coverage.iter().any(|&c| c > 0));
        }
    }

    #[test]
    fn right_to_left_text_is_laid_out_from_the_right() {
        let r = TextRenderer::new();
        let f = font("");
        let shaped = r.shape("a\u{05D0}\u{05D1}", (&f).into()).expect("shape");
        let clusters: Vec<usize> = shaped.glyphs.iter().map(|g| g.cluster).collect();
        assert_eq!(clusters, [0, 3, 1]);
        assert!(shaped.glyphs[1].rtl && !shaped.glyphs[0].rtl);
    }

    #[cfg(all(windows, feature = "system-fonts"))]
    #[test]
    fn features_switch_ligatures() {
        let r = TextRenderer::new();
        let on = Font::new("Calibri", 24.0);
        let off = on.clone().feature("liga", 0);
        let ligated = r.shape("fi", (&on).into()).expect("shape").glyphs.len();
        let apart = r.shape("fi", (&off).into()).expect("shape").glyphs.len();
        assert_eq!((ligated, apart), (1, 2));
    }

    #[cfg(all(windows, feature = "system-fonts"))]
    #[test]
    fn variations_move_a_variable_font() {
        let r = TextRenderer::new();
        let light = Font::new("Bahnschrift", 24.0).variation("wght", 300.0);
        let heavy = light.clone().variation("wght", 700.0);
        let ink = |font: &Font| {
            let shaped = r.shape("H", font.into()).expect("shape");
            let g = shaped.glyphs[0];
            let cov = r.glyph_coverage(g.face, g.id, 24.0).expect("coverage");
            cov.coverage.iter().map(|&c| u32::from(c)).sum::<u32>()
        };
        let (light_ink, heavy_ink) = (ink(&light), ink(&heavy));
        assert!(heavy_ink > light_ink * 5 / 4, "{heavy_ink} vs {light_ink}");
    }

    #[test]
    fn vertical_text_runs_down_a_column() {
        let r = TextRenderer::new();
        let f = Font::new("", 24.0).vertical(true);
        let shaped = r.shape("日本", (&f).into()).expect("shape");
        assert!(shaped.vertical);
        assert!(shaped.glyphs.iter().all(|g| g.advance > 0.0));
        let m = r.measure_text("日本", (&f).into()).expect("measure");
        assert_eq!((m.width, m.ascent), (24.0, 0.0));
        assert!(m.height > 30.0);
        let (mask, ascent, _) = r.render_text_subpixel("日本", (&f).into()).expect("mask");
        assert_eq!(ascent, 0.0);
        assert!(mask.height > mask.width);
    }

    #[test]
    fn drawing_the_same_text_twice_raises_the_hits() {
        let _still = fonts::TEST_GUARD.read();
        let r = TextRenderer::new();
        let f = font("");
        let before = cache_stats();
        r.render_text_subpixel("cached", (&f).into()).expect("mask");
        let once = cache_stats();
        r.render_text_subpixel("cached", (&f).into()).expect("mask");
        let twice = cache_stats();
        assert!(once.mask.misses > before.mask.misses);
        assert!(twice.mask.hits > once.mask.hits, "{once:?} then {twice:?}");
        assert!(twice.mask.entries >= 1);
    }
}
