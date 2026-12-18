//! Upright bars side by side, one colour: a waveform's min and max per column.

use crate::clip::ClipBox;
use crate::geometry::rect::Rect;
use crate::math::{ceil, floor, round};
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::Paint;
use crate::paint::color::Color;
use crate::raster::band::Band;
use crate::raster::blend::ConstSrc;
use crate::raster::pixel;
use crate::raster::rect;

/// Fills one bar `wide` wide per entry of `spans`, left to right from `x`; a span is
/// `(top, bottom)`. Draws what `rect::draw` does bar by bar, quicker for bars under a pixel
/// wide, which share their pixel columns.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::columns;
///
/// let mut buf = [0u32; 16];
/// let spans = [(0.0, 4.0), (1.0, 3.0)];
/// let red = Color::rgb(255, 0, 0);
/// columns::draw(
///     1.0,
///     1.0,
///     &spans,
///     red,
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     4,
///     ClipBox::surface(4, 4),
/// );
/// assert_eq!(buf[1], 0xffff_0000);
/// assert_eq!(buf[4], 0);
/// ```
#[allow(clippy::too_many_arguments)]
pub fn draw(
    x: f32,
    wide: f32,
    spans: &[(f32, f32)],
    color: Color,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
) {
    if wide <= 0.0 || wide.is_nan() {
        return;
    }
    let paint = Paint::new().color(color);
    let src =
        (mode == BlendMode::Normal).then(|| ConstSrc::new(pixel::color_to_u32(color), buf.space()));
    // Start at the first column the clip reaches. Stop past its right edge.
    let first = floor((clip.left() - x) / wide).max(0.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    for (i, &(top, bottom)) in spans.iter().enumerate().skip(first as usize) {
        let left = x + i as f32 * wide;
        if left >= clip.right() {
            break;
        }
        let bar = Rect::new(left, top, wide, bottom - top);
        match src {
            Some(src) if floor(left + wide) < ceil(left) + 1.0 => {
                thin(&bar, color, src, buf, bw, clip);
            }
            _ => rect::draw(&bar, &paint, mode, buf, bw, clip),
        }
    }
}

/// `bar`, which holds no whole pixel column, down each pixel column it touches. Each pixel has
/// the coverage `rect::draw` gives it.
fn thin(bar: &Rect, color: Color, src: ConstSrc, buf: &mut Band<'_>, bw: u32, clip: ClipBox) {
    let x0 = f32_to_u32_clamped(floor(bar.x).max(clip.left())).min(clip.x1);
    let y0 = f32_to_u32_clamped(floor(bar.y).max(clip.top())).min(clip.y1);
    let x1 = f32_to_u32_clamped(ceil(bar.right()).max(clip.left())).min(clip.x1);
    let y1 = f32_to_u32_clamped(ceil(bar.bottom()).max(clip.top())).min(clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // rows with every pixel of the column covered
    let whole = f32_to_u32_clamped(ceil(bar.y)).clamp(y0, y1)
        ..f32_to_u32_clamped(floor(bar.bottom())).clamp(y0, y1);
    let whole = if whole.start < whole.end {
        whole
    } else {
        y0..y0
    };
    for x in x0..x1 {
        let across = rect::coverage(x, bar.x, bar.right());
        if across <= 0.0 {
            continue;
        }
        let alpha = |cov: f32| f32_to_u32_clamped(round(f32::from(color.a) * cov));
        let mut last = None;
        let mut put = |buf: &mut Band<'_>, y: u32, alpha: u32| {
            if let Some(px) = buf.get_mut((y * bw + x) as usize) {
                let out = match last {
                    Some((dst, a, out)) if dst == *px && a == alpha => out,
                    _ => src.over_at_alpha(*px, alpha),
                };
                last = Some((*px, alpha, out));
                *px = out;
            }
        };
        let side = alpha(across);
        for y in whole.clone() {
            put(buf, y, side);
        }
        for y in (y0..y1).filter(|y| !whole.contains(y)) {
            let cov = across * rect::coverage(y, bar.y, bar.bottom());
            if cov > 0.0 {
                put(buf, y, alpha(cov));
            }
        }
    }
}

#[cfg(test)]
mod same_as_rects {
    use alloc::vec::Vec;

    use super::draw;
    use crate::clip::ClipBox;
    use crate::geometry::rect::Rect;
    use crate::paint::color::Color;
    use crate::paint::{BlendMode, Paint};
    use crate::raster::band::Band;
    use crate::raster::blend::BlendSpace;
    use crate::raster::rect;

    const W: u32 = 40;
    const H: u32 = 30;

    fn spans() -> Vec<(f32, f32)> {
        (0..90)
            .map(|i| {
                let a = (i * 37 % 23) as f32 * 0.43;
                (a + 0.2, a + 4.0 + (i % 7) as f32 * 2.1)
            })
            .collect()
    }

    fn backdrop() -> Vec<u32> {
        (0..W * H)
            .map(|i| if i % 5 == 0 { 0xff30_5090 } else { 0xff10_1820 })
            .collect()
    }

    fn by_rects(x: f32, wide: f32, color: Color, space: BlendSpace, clip: ClipBox) -> Vec<u32> {
        let mut px = backdrop();
        let paint = Paint::new().color(color);
        let mut band = Band::whole(&mut px).in_space(space);
        for (i, (top, bottom)) in spans().into_iter().enumerate() {
            let bar = Rect::new(x + i as f32 * wide, top, wide, bottom - top);
            rect::draw(&bar, &paint, BlendMode::Normal, &mut band, W, clip);
        }
        px
    }

    fn by_columns(x: f32, wide: f32, color: Color, space: BlendSpace, clip: ClipBox) -> Vec<u32> {
        let mut px = backdrop();
        let mut band = Band::whole(&mut px).in_space(space);
        draw(
            x,
            wide,
            &spans(),
            color,
            BlendMode::Normal,
            &mut band,
            W,
            clip,
        );
        px
    }

    #[test]
    fn columns_match_the_rects_they_stand_for() {
        let cuts = [
            ClipBox::surface(W, H),
            ClipBox {
                x0: 5,
                y0: 3,
                x1: 31,
                y1: 22,
            },
        ];
        let colors = [
            Color::rgb(250, 120, 10),
            Color::rgba(250, 120, 10, 140),
            Color::rgba(0, 0, 0, 0),
        ];
        for space in [BlendSpace::Srgb, BlendSpace::Linear] {
            for clip in cuts {
                for color in colors {
                    for (x, wide) in [(0.0, 0.43), (2.3, 0.9), (1.5, 1.0), (0.4, 2.6), (3.0, 0.25)]
                    {
                        assert_eq!(
                            by_columns(x, wide, color, space, clip),
                            by_rects(x, wide, color, space, clip),
                            "{x} {wide} {color:?} {space:?}"
                        );
                    }
                }
            }
        }
    }
}
