//! Glyphs drawn from a picture in the font instead of an outline, such as emoji.

use crate::text::glyph::FaceData;
use aurea_font::Font as OurFont;
use aurea_image::{Limits, decode};
use aurea_math::ceil;
use aurea_raster::image::Image;
use aurea_raster::numeric::f32_to_u32_clamped;

/// The most pixels a glyph picture may have; bigger ones are not drawn.
const MAX_PIXELS: u64 = 1 << 22;

/// A glyph's picture at the size asked for.
#[derive(Debug, Clone)]
pub struct ColorGlyph {
    /// The picture, as near the size it is drawn at as the font allows.
    pub image: Image,
    /// From the pen to the picture's left edge, in pixels.
    pub left: f32,
    /// From the baseline up to the picture's top edge, in pixels.
    pub top: f32,
    /// The size it is drawn at, in pixels.
    pub width: f32,
    /// See `width`.
    pub height: f32,
}

/// `glyph` of `face` at `size` pixels per em, when the face keeps it as a picture.
pub(crate) fn color_glyph(face: &FaceData, glyph: u16, size: f32) -> Option<ColorGlyph> {
    let font = OurFont::from_index(face.bytes(), face.index()).ok()?;
    let ppem = u16::try_from(f32_to_u32_clamped(ceil(size)).max(1)).unwrap_or(u16::MAX);
    let bitmap = font.color_bitmap(glyph, ppem)?;
    let limits = Limits {
        max_pixels: MAX_PIXELS,
        ..Limits::default()
    };
    let decoded = decode(bitmap.png, &limits).ok()?;
    let scale = size / f32::from(bitmap.ppem);
    let width = decoded.width as f32 * scale;
    let height = decoded.height as f32 * scale;
    let mut image = Image::new(decoded.width, decoded.height, decoded.pixels);
    let target = (
        f32_to_u32_clamped(ceil(width)).max(1),
        f32_to_u32_clamped(ceil(height)).max(1),
    );
    // made small once here; larger ones scale up as they are drawn
    if target.0 < image.width && target.1 < image.height {
        image = image.downsampled(target.0, target.1).ok()?;
    }
    Some(ColorGlyph {
        image,
        left: bitmap.left as f32 * scale,
        top: bitmap.top as f32 * scale,
        width,
        height,
    })
}
