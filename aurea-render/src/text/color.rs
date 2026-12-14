//! Glyphs drawn from a picture in the font instead of an outline, such as emoji.

use crate::text::glyph::{FaceData, FaceId};
use crate::text::outline::outline_coverage;
use crate::text::platform::PlatformTextRasterizer;
use alloc::vec;
use alloc::vec::Vec;
use aurea_font::Font as OurFont;
use aurea_font::table::colr::TEXT_COLOR;
use aurea_foundation::AureaResult;
use aurea_image::{Limits, decode};
use aurea_math::ceil;
use aurea_raster::image::Image;
use aurea_raster::numeric::{f32_to_u8_clamped, f32_to_u32_clamped};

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
    let Some(bitmap) = font.color_bitmap(glyph, ppem) else {
        return layered(face, &font, glyph, size);
    };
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

/// Whether `face` keeps colour glyphs: pictures in `sbix` or `CBDT`, or layers in `COLR`.
pub(crate) fn colored(face: &FaceData) -> bool {
    OurFont::from_index(face.bytes(), face.index()).is_ok_and(|font| has_color_table(&font))
}

/// See [`colored`].
pub(crate) fn has_color_table(font: &OurFont) -> bool {
    font.sbix().is_some() || font.cbdt().is_some() || font.colr().is_some()
}

/// Whether `glyph` of `face` is drawn from a picture or colour layers, not from its outline.
pub(crate) fn has_picture(face: &FaceData, glyph: u16) -> bool {
    OurFont::from_index(face.bytes(), face.index()).is_ok_and(|font| {
        font.color_bitmap(glyph, 0).is_some()
            || font.colr().is_some_and(|colr| colr.layers(glyph).is_some())
    })
}

/// Whether `glyph` is drawn as a picture alone. A `COLR` glyph keeps a plain outline too, which
/// must not show under its picture.
pub(crate) fn draws_picture(
    rasterizer: &dyn PlatformTextRasterizer,
    face: FaceId,
    glyph: u16,
) -> AureaResult<bool> {
    Ok(rasterizer.draws_in_color(face) && has_picture(rasterizer.face_data(face)?.as_ref(), glyph))
}

/// `glyph` built from its `COLR` layers: each layer's outline in its `CPAL` colour, bottom first.
fn layered(face: &FaceData, font: &OurFont<'_>, glyph: u16, size: f32) -> Option<ColorGlyph> {
    let cpal = font.cpal();
    let layers: Vec<_> = font
        .colr()?
        .layers(glyph)?
        .map(|layer| {
            // the text's own colour is not known here: black, as an emoji font rarely asks for it
            let color = (layer.color != TEXT_COLOR)
                .then(|| cpal.and_then(|p| p.color(layer.color)))
                .flatten()
                .unwrap_or([0, 0, 0, 255]);
            (outline_coverage(face, layer.glyph, size, 1.0), color)
        })
        .filter(|(c, _)| c.width > 0 && c.height > 0)
        .collect();
    let (x0, y0) = layers.iter().fold((i32::MAX, i32::MAX), |(x, y), (c, _)| {
        (x.min(c.left), y.min(c.top))
    });
    let (x1, y1) = layers.iter().fold((i32::MIN, i32::MIN), |(x, y), (c, _)| {
        (
            x.max(c.left.saturating_add_unsigned(c.width)),
            y.max(c.top.saturating_add_unsigned(c.height)),
        )
    });
    let (w, h) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    for (cov, color) in &layers {
        let (dx, dy) = (
            (cov.left - x0).unsigned_abs(),
            (cov.top - y0).unsigned_abs(),
        );
        for row in 0..cov.height {
            for col in 0..cov.width {
                let a = cov.coverage[(row * cov.width + col) as usize];
                if a == 0 {
                    continue;
                }
                let at = (((dy + row) * w + dx + col) * 4) as usize;
                over(&mut rgba[at..at + 4], *color, a);
            }
        }
    }
    Some(ColorGlyph {
        image: Image::new(w, h, rgba),
        left: x0 as f32,
        top: -y0 as f32,
        width: w as f32,
        height: h as f32,
    })
}

/// `color` laid over the straight-alpha pixel `dst` at `coverage`.
fn over(dst: &mut [u8], color: [u8; 4], coverage: u8) {
    let sa = f32::from(color[3]) * f32::from(coverage) / (255.0 * 255.0);
    let da = f32::from(dst[3]) / 255.0;
    let out = sa + da * (1.0 - sa);
    if out <= 0.0 {
        return;
    }
    for i in 0..3 {
        let mixed = (f32::from(color[i]) * sa + f32::from(dst[i]) * da * (1.0 - sa)) / out;
        dst[i] = f32_to_u8_clamped(mixed);
    }
    dst[3] = f32_to_u8_clamped(out * 255.0);
}
