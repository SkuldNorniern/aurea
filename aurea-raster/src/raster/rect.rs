//! Rects: analytic coverage at the edges, spans between them.

use crate::clip::ClipBox;
use crate::geometry::rect::Rect;
use crate::math::{ceil, floor, round};
use crate::numeric::f32_to_i32_clamped;
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::Paint;
use crate::paint::PaintStyle;
use crate::raster::band::Band;
use crate::raster::blend::ConstSrc;
use crate::raster::pixel;

struct RectFillCtx<'a> {
    clip: ClipBox,
    paint: &'a Paint,
    mode: BlendMode,
    xl: f32,
    xr: f32,
    c_full: u32,
    opaque_fast: bool,
    const_src: Option<ConstSrc>,
}

/// Sets the pixels under `rect` to packed `0xAARRGGBB` `color`, inside `clip`. No blending.
/// Edges are snapped out to whole pixels.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::rect;
///
/// let mut buf = [0u32; 16];
/// rect::clear(
///     &Rect::new(1.0, 1.0, 2.0, 2.0),
///     0xff00_ff00,
///     &mut Band::whole(&mut buf),
///     4,
///     ClipBox::surface(4, 4),
/// );
/// assert_eq!(buf[5], 0xff00_ff00);
/// assert_eq!(buf[0], 0);
/// ```
pub fn clear(rect: &Rect, color: u32, buf: &mut Band<'_>, bw: u32, clip: ClipBox) {
    if clip.is_empty() {
        return;
    }
    let x0 = f32_to_u32_clamped(floor(rect.x).clamp(clip.left(), clip.right()));
    let y0 = f32_to_u32_clamped(floor(rect.y).clamp(clip.top(), clip.bottom()));
    let x1 = f32_to_u32_clamped(ceil(rect.x + rect.width).clamp(clip.left(), clip.right()));
    let y1 = f32_to_u32_clamped(ceil(rect.y + rect.height).clamp(clip.top(), clip.bottom()));

    for y in y0..y1 {
        let start = (y * bw + x0) as usize;
        let end = (y * bw + x1) as usize;
        buf[start..end].fill(color);
    }
}

/// Fills or strokes `rect` with `paint`, blended with `mode`, inside `clip`. A stroke is centred
/// on the edges. Dashes, caps and joins are not drawn here: check
/// [`Paint::needs_path_stroke`](crate::paint::Paint::needs_path_stroke) first.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::paint::{BlendMode, Paint};
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::rect;
///
/// let mut buf = [0u32; 16];
/// let paint = Paint::new().color(Color::rgb(255, 0, 0));
/// rect::draw(
///     &Rect::new(1.0, 1.0, 2.0, 2.0),
///     &paint,
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     4,
///     ClipBox::surface(4, 4),
/// );
/// assert_eq!(buf[5], 0xffff_0000);
/// ```
pub fn draw(
    rect: &Rect,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
) {
    let reach = match paint.style {
        PaintStyle::Fill => 0.0,
        PaintStyle::Stroke => paint.stroke_width / 2.0,
    };
    let x0 = f32_to_u32_clamped(floor(rect.x - reach).max(clip.left())).min(clip.x1);
    let y0 = f32_to_u32_clamped(floor(rect.y - reach).max(clip.top())).min(clip.y1);
    let x1 = f32_to_u32_clamped(ceil(rect.x + rect.width + reach).max(clip.left())).min(clip.x1);
    let y1 = f32_to_u32_clamped(ceil(rect.y + rect.height + reach).max(clip.top())).min(clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    match paint.style {
        PaintStyle::Fill => fill_rect_region(rect, paint, mode, buf, bw, clip, x0, y0, x1, y1),
        PaintStyle::Stroke => stroke_rect_region(rect, paint, mode, buf, bw, clip, x0, y0, x1, y1),
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect_region(
    rect: &Rect,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) {
    if paint.brush.color().a == 255 && mode == BlendMode::Normal && on_pixel_grid(rect) {
        let c = pixel::color_to_u32(paint.brush.color());
        for y in y0..y1 {
            let start = (y * bw + x0) as usize;
            let end = (y * bw + x1) as usize;
            if end <= buf.len() {
                buf[start..end].fill(c);
            }
        }
    } else {
        fill_rect_region_translucent(rect, paint, mode, buf, bw, clip, x0, y0, x1, y1);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect_region_translucent(
    rect: &Rect,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) {
    let xl = rect.x;
    let xr = rect.x + rect.width;
    let yl = rect.y;
    let yr = rect.y + rect.height;

    let xi0 = f32_to_i32_clamped(ceil(xl))
        .clamp(x0 as i32, x1 as i32)
        .unsigned_abs();
    let xi1 = f32_to_i32_clamped(floor(xr))
        .clamp(x0 as i32, x1 as i32)
        .unsigned_abs();
    let has_full_x = xi0 < xi1;
    let yi0 = f32_to_i32_clamped(ceil(yl))
        .clamp(y0 as i32, y1 as i32)
        .unsigned_abs();
    let yi1 = f32_to_i32_clamped(floor(yr))
        .clamp(y0 as i32, y1 as i32)
        .unsigned_abs();

    let const_src = (mode == BlendMode::Normal)
        .then(|| ConstSrc::new(pixel::color_to_u32(paint.brush.color()), buf.space()));
    let ctx = RectFillCtx {
        clip,
        paint,
        mode,
        xl,
        xr,
        c_full: pixel::color_to_u32(paint.brush.color()),
        opaque_fast: mode == BlendMode::Normal && paint.brush.color().a == 255,
        const_src,
    };

    for y in y0..y1 {
        let row_cov = if y >= yi0 && y < yi1 {
            1.0
        } else {
            rect_cov_y(y, yl, yr)
        };
        if row_cov <= 0.0 {
            continue;
        }
        fill_rect_row_translucent(buf, bw, &ctx, x0, x1, xi0, xi1, has_full_x, y, row_cov);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect_row_translucent(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &RectFillCtx,
    x0: u32,
    x1: u32,
    xi0: u32,
    xi1: u32,
    has_full_x: bool,
    y: u32,
    row_cov: f32,
) {
    if !has_full_x {
        fill_rect_edge_span(buf, bw, ctx, x0, x1, y, row_cov);
        return;
    }

    fill_rect_edge_span(buf, bw, ctx, x0, xi0, y, row_cov);

    if row_cov >= 1.0 {
        // a clip may reach past the buffer's rows: those spans are skipped
        if ctx.opaque_fast {
            let row_start = y as usize * bw as usize;
            if let Some(pixels) = buf.get_mut(row_start + xi0 as usize..row_start + xi1 as usize) {
                pixels.fill(ctx.c_full);
            }
        } else if let Some(src) = ctx.const_src {
            let row_start = y as usize * bw as usize;
            let span = row_start + xi0 as usize..row_start + xi1 as usize;
            if let Some(pixels) = buf.get_mut(span) {
                src.over_span(pixels);
            }
        } else {
            for x in xi0..xi1 {
                pixel::put(buf, bw, ctx.clip, x as i32, y as i32, ctx.c_full, ctx.mode);
            }
        }
    } else {
        blend_span_at(buf, bw, ctx, xi0, xi1, y, row_cov);
    }

    fill_rect_edge_span(buf, bw, ctx, xi1, x1, y, row_cov);
}

/// [`blend_at`] over `xa..xb` on row `y`, where every pixel has coverage `cov`.
fn blend_span_at(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &RectFillCtx,
    xa: u32,
    xb: u32,
    y: u32,
    cov: f32,
) {
    if let Some(src) = ctx.const_src {
        // Only the part of the span inside the clip is drawn.
        let clip = ctx.clip;
        let (sa, sb) = (xa.max(clip.x0), xb.min(clip.x1));
        if y < clip.y0 || y >= clip.y1 || sa >= sb {
            return;
        }
        let alpha = f32_to_u32_clamped(round(f32::from(ctx.paint.brush.color().a) * cov));
        let row_start = (y * bw) as usize;
        if let Some(pixels) = buf.get_mut(row_start + sa as usize..row_start + sb as usize) {
            src.over_span_at_alpha(pixels, alpha);
            return;
        }
    }
    for x in xa..xb {
        blend_at(buf, bw, ctx, x, y, cov);
    }
}

fn blend_at(buf: &mut Band<'_>, bw: u32, ctx: &RectFillCtx, x: u32, y: u32, cov: f32) {
    let alpha = f32_to_u32_clamped(round(f32::from(ctx.paint.brush.color().a) * cov));
    match ctx.const_src {
        Some(src) => {
            if !ctx.clip.contains(x as i32, y as i32) {
                return;
            }
            let idx = (y * bw + x) as usize;
            if idx >= buf.len() {
                return;
            }
            buf[idx] = src.over_at_alpha(buf[idx], alpha);
        }
        None => {
            let c = pixel::color_to_u32_with_coverage(ctx.paint.brush.color(), cov);
            pixel::put(buf, bw, ctx.clip, x as i32, y as i32, c, ctx.mode);
        }
    }
}

fn fill_rect_edge_span(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &RectFillCtx,
    xa: u32,
    xb: u32,
    y: u32,
    row_cov: f32,
) {
    for x in xa..xb {
        let cov = rect_cov_x(x, ctx.xl, ctx.xr) * row_cov;
        if cov <= 0.0 {
            continue;
        }
        blend_at(buf, bw, ctx, x, y, cov);
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rect_region(
    rect: &Rect,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) {
    let half = paint.stroke_width / 2.0;
    if half <= 0.0 {
        return;
    }
    let outer = Rect::new(
        rect.x - half,
        rect.y - half,
        rect.width + 2.0 * half,
        rect.height + 2.0 * half,
    );
    let inner = Rect::new(
        rect.x + half,
        rect.y + half,
        (rect.width - 2.0 * half).max(0.0),
        (rect.height - 2.0 * half).max(0.0),
    );
    if inner.width <= 0.0 || inner.height <= 0.0 {
        let fill = paint.clone().style(PaintStyle::Fill);
        return fill_rect_region(&outer, &fill, mode, buf, bw, clip, x0, y0, x1, y1);
    }
    let const_src = (mode == BlendMode::Normal)
        .then(|| ConstSrc::new(pixel::color_to_u32(paint.brush.color()), buf.space()));
    let ctx = RectFillCtx {
        clip,
        paint,
        mode,
        xl: outer.x,
        xr: outer.right(),
        c_full: pixel::color_to_u32(paint.brush.color()),
        opaque_fast: mode == BlendMode::Normal && paint.brush.color().a == 255,
        const_src,
    };
    let band = |from: f32, to: f32| {
        f32_to_u32_clamped(floor(from)).clamp(x0, x1)..f32_to_u32_clamped(ceil(to)).clamp(x0, x1)
    };
    let left = band(outer.x, inner.x);
    let right = band(inner.right(), outer.right());
    for y in y0..y1 {
        let out_y = rect_cov_y(y, outer.y, outer.bottom());
        if out_y <= 0.0 {
            continue;
        }
        let in_y = rect_cov_y(y, inner.y, inner.bottom());
        let cov_at = |x: u32| {
            out_y * rect_cov_x(x, outer.x, outer.right())
                - in_y * rect_cov_x(x, inner.x, inner.right())
        };
        let stroke_at = |buf: &mut Band<'_>, x: u32| {
            let cov = cov_at(x);
            if cov <= 0.0 {
                return;
            }
            if cov >= 1.0 && ctx.opaque_fast {
                pixel::put(buf, bw, clip, x as i32, y as i32, ctx.c_full, mode);
            } else {
                blend_at(buf, bw, &ctx, x, y, cov.min(1.0));
            }
        };
        if in_y >= 1.0 {
            for x in left.clone().chain(right.clone()) {
                stroke_at(buf, x);
            }
            continue;
        }
        // Only the columns holding an outer or inner edge can have a coverage that differs
        // from their neighbours, so each run between them is one span.
        let mut edges = [u32::MAX; 4];
        for (slot, e) in edges
            .iter_mut()
            .zip([outer.x, outer.right(), inner.x, inner.right()])
        {
            let f = floor(e);
            if f >= x0 as f32 && f < x1 as f32 {
                *slot = f32_to_u32_clamped(f);
            }
        }
        edges.sort_unstable();
        let run = |buf: &mut Band<'_>, from: u32, to: u32| {
            if from < to {
                let cov = cov_at(from);
                if cov > 0.0 {
                    blend_span_at(buf, bw, &ctx, from, to, y, cov.min(1.0));
                }
            }
        };
        let mut from = x0;
        for e in edges {
            if e >= x1 || e < from {
                continue;
            }
            run(buf, from, e);
            stroke_at(buf, e);
            from = e + 1;
        }
        run(buf, from, x1);
    }
}

fn on_pixel_grid(rect: &Rect) -> bool {
    [rect.x, rect.y, rect.right(), rect.bottom()]
        .iter()
        .all(|v| (*v - round(*v)).abs() < 1e-3)
}

/// How much of pixel `at` the span `lo..hi` covers, along one axis.
pub(crate) fn coverage(at: u32, lo: f32, hi: f32) -> f32 {
    ((at as f32 + 1.0).min(hi) - (at as f32).max(lo)).clamp(0.0, 1.0)
}

fn rect_cov_x(x: u32, xl: f32, xr: f32) -> f32 {
    coverage(x, xl, xr)
}

fn rect_cov_y(y: u32, yl: f32, yr: f32) -> f32 {
    coverage(y, yl, yr)
}

#[cfg(test)]
mod outline {
    use alloc::{vec, vec::Vec};

    use crate::clip::ClipBox;
    use crate::raster::band::Band;

    use crate::geometry::rect::Rect;
    use crate::paint::BlendMode;
    use crate::paint::Paint;
    use crate::paint::PaintStyle;
    use crate::paint::color::Color;

    fn stroke_split(split: u32) -> Vec<u32> {
        let (w, h) = (20, 10);
        let mut buf = vec![0u32; (w * h) as usize];
        let rect = Rect::new(2.0, 2.0, 16.0, 6.0);
        let paint = Paint::new()
            .color(Color::rgb(255, 0, 0))
            .style(PaintStyle::Stroke)
            .stroke_width(1.0);
        for clip in [
            ClipBox {
                x0: 0,
                y0: 0,
                x1: split,
                y1: h,
            },
            ClipBox {
                x0: split,
                y0: 0,
                x1: w,
                y1: h,
            },
        ] {
            super::draw(
                &rect,
                &paint,
                BlendMode::Normal,
                &mut Band::whole(&mut buf),
                w,
                clip,
            );
        }
        buf
    }

    #[test]
    fn a_split_rectangle_has_no_edge_at_the_split() {
        let buf = stroke_split(10);
        let at = |x: u32, y: u32| buf[(y * 20 + x) as usize];
        assert_eq!(at(9, 4), 0);
        assert_eq!(at(10, 4), 0);
        assert_ne!(at(2, 4), 0);
        assert_ne!(at(17, 4), 0);
        assert_ne!(at(9, 2), 0);
        assert_ne!(at(10, 7), 0);
    }

    #[test]
    fn splitting_does_not_change_the_outline() {
        assert_eq!(stroke_split(10), stroke_split(20));
    }
}

#[cfg(test)]
mod coverage {
    use super::draw;
    use crate::clip::ClipBox;
    use crate::geometry::rect::Rect;
    use crate::paint::BlendMode;
    use crate::paint::Paint;
    use crate::paint::PaintStyle;
    use crate::paint::color::Color;
    use crate::raster::band::Band;
    use alloc::vec;

    const SIDE: u32 = 64;

    fn covered(rect: Rect, paint: &Paint) -> f32 {
        let mut px = vec![0_u32; (SIDE * SIDE) as usize];
        draw(
            &rect,
            paint,
            BlendMode::Normal,
            &mut Band::whole(&mut px),
            SIDE,
            ClipBox::surface(SIDE, SIDE),
        );
        px.iter().map(|p| (p >> 24) as f32 / 255.0).sum()
    }

    #[test]
    fn a_fractional_rect_covers_its_area() {
        let white = Paint::new().color(Color::rgb(255, 255, 255));
        let area = covered(Rect::new(1.25, 2.5, 10.5, 7.25), &white);
        assert!((area - 76.125).abs() < 0.5, "{area}");
    }

    #[test]
    fn a_stroked_rect_covers_its_ring() {
        let line = Paint::new()
            .color(Color::rgb(255, 255, 255))
            .style(PaintStyle::Stroke)
            .stroke_width(1.5);
        let area = covered(Rect::new(4.25, 5.5, 20.5, 10.25), &line);
        let ring = 22.0 * 11.75 - 19.0 * 8.75;
        assert!((area - ring).abs() < 1.0, "{area} and {ring}");
    }

    #[test]
    fn a_clip_past_the_buffer_paints_opaque_as_translucent_does() {
        use crate::geometry::point::Point;
        use crate::raster::circle;
        // 4 x 4 pixels under a 4 x 8 clip, each shape reaching a row past the buffer
        let drawn = |alpha: u8, circle_too: bool| {
            let mut px = vec![0_u32; 16];
            let paint = Paint::new().color(Color::rgba(255, 0, 0, alpha));
            let (band, clip) = (&mut Band::whole(&mut px), ClipBox::surface(4, 8));
            if circle_too {
                circle::draw(
                    Point::new(2.0, 3.5),
                    2.0,
                    &paint,
                    BlendMode::Normal,
                    band,
                    4,
                    clip,
                );
            } else {
                draw(
                    &Rect::new(0.5, 2.0, 2.0, 3.0),
                    &paint,
                    BlendMode::Normal,
                    band,
                    4,
                    clip,
                );
            }
            px.iter().filter(|&&p| p != 0).count()
        };
        for circle_too in [false, true] {
            assert_eq!(drawn(255, circle_too), drawn(128, circle_too));
        }
    }
}
