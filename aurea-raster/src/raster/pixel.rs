//! One pixel at a time: colours as words, and writes that respect the clip.

use crate::clip::ClipBox;
use crate::math::round;
use crate::numeric::f32_to_u8_clamped;
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::Paint;
use crate::paint::brush::Brush;
use crate::paint::color::Color;
use crate::raster::band::Band;
use crate::raster::blend::blend_pixel;

/// Blends packed `color` onto the pixel at `(x, y)` of a `w`-wide buffer, if the clip contains
/// it. An opaque colour in Normal mode overwrites the pixel.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::pixel::put;
///
/// let mut buf = [0u32; 16];
/// let clip = ClipBox::surface(4, 4);
/// put(&mut Band::whole(&mut buf), 4, clip, 1, 1, 0xffff_0000, BlendMode::Normal);
/// put(&mut Band::whole(&mut buf), 4, clip, -1, 1, 0xffff_0000, BlendMode::Normal);
/// assert_eq!(buf[5], 0xffff_0000);
/// assert_eq!(buf.iter().filter(|&&p| p != 0).count(), 1);
/// ```
#[inline]
pub fn put(buf: &mut Band<'_>, w: u32, clip: ClipBox, x: i32, y: i32, color: u32, mode: BlendMode) {
    if !clip.contains(x, y) {
        return;
    }
    // an unbounded clip lets anything through: off the buffer's sides, rows or past usize
    let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
        return;
    };
    let Some(idx) = (x < w as usize)
        .then(|| y.checked_mul(w as usize)?.checked_add(x))
        .flatten()
        .filter(|&i| i < buf.len())
    else {
        return;
    };
    if mode == BlendMode::Normal && (color >> 24) == 255 {
        buf[idx] = color;
    } else {
        let dst = buf[idx];
        buf[idx] = blend_pixel(color, dst, mode, buf.space());
    }
}

/// Packs a colour as `0xAARRGGBB`.
///
/// ```
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::pixel::color_to_u32;
///
/// assert_eq!(color_to_u32(Color::rgba(0x11, 0x22, 0x33, 0x44)), 0x4411_2233);
/// ```
pub fn color_to_u32(c: Color) -> u32 {
    (u32::from(c.a) << 24) | (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

/// Packs a colour as `0xAARRGGBB` with its alpha scaled by `cov`.
///
/// ```
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::pixel::color_to_u32_with_coverage;
///
/// assert_eq!(color_to_u32_with_coverage(Color::rgb(255, 0, 0), 1.0), 0xffff_0000);
/// assert_eq!(color_to_u32_with_coverage(Color::rgb(255, 0, 0), 0.0), 0x00ff_0000);
/// ```
pub fn color_to_u32_with_coverage(c: Color, cov: f32) -> u32 {
    let a = f32_to_u32_clamped(round(f32::from(c.a) * cov));
    (a << 24) | (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

/// Whether a `width` by `height` buffer of `per_pixel` bytes fits in `len`, without overflow.
///
/// ```
/// use aurea_raster::raster::pixel::bytes_fit;
///
/// assert!(bytes_fit(2, 2, 4, 16));
/// assert!(!bytes_fit(2, 2, 4, 15));
/// ```
pub fn bytes_fit(width: u32, height: u32, per_pixel: usize, len: usize) -> bool {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(per_pixel))
        .is_some_and(|need| len >= need)
}

/// `v` scaled by `factor`, rounded.
///
/// ```
/// use aurea_raster::raster::pixel::scale_u8;
///
/// assert_eq!(scale_u8(200, 0.5), 100);
/// assert_eq!(scale_u8(200, 2.0), 200);
/// ```
pub fn scale_u8(v: u8, factor: f32) -> u8 {
    if factor >= 1.0 {
        return v;
    }
    f32_to_u8_clamped(round(f32::from(v) * factor))
}

/// `c` with its alpha scaled by `alpha`.
///
/// ```
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::pixel::fade_color;
///
/// let c = Color::rgb(10, 20, 30);
/// assert_eq!(fade_color(c, 0.0).a, 0);
/// assert_eq!(fade_color(c, 1.0), c);
/// ```
pub fn fade_color(c: Color, alpha: f32) -> Color {
    if alpha >= 1.0 {
        return c;
    }
    Color {
        a: f32_to_u8_clamped(round(f32::from(c.a) * alpha)),
        ..c
    }
}

/// `paint` in its one colour, faded by `alpha`.
///
/// ```
/// use aurea_raster::paint::Paint;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::pixel::fade_paint;
///
/// let paint = Paint::new().color(Color::rgba(0, 0, 0, 200));
/// assert_eq!(fade_paint(&paint, 0.0).brush.color().a, 0);
/// ```
pub fn fade_paint(paint: &Paint, alpha: f32) -> Paint {
    if alpha >= 1.0 {
        return paint.clone();
    }
    let mut faded = paint.clone();
    faded.brush = Brush::Solid(fade_color(paint.brush.color(), alpha));
    faded
}

#[cfg_attr(not(test), allow(dead_code))]
/// The pixel at `(x, y)`, or 0 outside the buffer.
///
/// ```
/// use aurea_raster::raster::pixel::pixel_at;
///
/// let buf = [1, 2, 3, 4];
/// assert_eq!(pixel_at(&buf, 2, 1, 1), 4);
/// assert_eq!(pixel_at(&buf, 2, 5, 5), 0);
/// ```
pub fn pixel_at(buf: &[u32], w: u32, x: u32, y: u32) -> u32 {
    let at = (x < w)
        .then(|| {
            (y as usize)
                .checked_mul(w as usize)?
                .checked_add(x as usize)
        })
        .flatten();
    at.and_then(|i| buf.get(i)).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_off_the_buffer_write_and_read_nothing_under_an_unbounded_clip() {
        let mut buf = [0u32; 16];
        let clip = ClipBox::unbounded();
        for (x, y) in [(0, 1 << 30), (-1, 1), (5, 0), (i32::MAX, i32::MAX), (1, -1)] {
            put(
                &mut Band::whole(&mut buf),
                4,
                clip,
                x,
                y,
                0xffff_0000,
                BlendMode::Normal,
            );
        }
        assert_eq!(buf, [0; 16]);
        buf[3] = 7;
        assert_eq!(pixel_at(&buf, 4, 3, 0), 7);
        assert_eq!(
            pixel_at(&buf, 4, 4, 0),
            0,
            "past the side, not the next row"
        );
        assert_eq!(pixel_at(&buf, 4, 0, u32::MAX), 0);
    }
}
