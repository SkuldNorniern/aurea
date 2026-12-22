//! Draws Windows metafiles (WMF and EMF) as vector shapes and real text on any canvas.

use crate::DrawingContext;
use crate::types::{Font, FontStyle, FontWeight, Image, Sampling, Transform};
use alloc::string::ToString;
use alloc::vec::Vec;
use aurea_foundation::{AureaError, AureaResult};
use aurea_image::metafile::{
    self as meta, Cap, FillRule, Gradient, GradientKind, HAlign, Join, MetaTarget,
    Paint as MetaPaint, Path as MetaPath, Point as MetaPoint, Segment, Stroke, TextRun, VAlign,
    Wrap,
};
use aurea_image::{Image as MetaImage, Limits};
use aurea_math::{ceil, floor, round, sqrt};
use aurea_raster::geometry::path::{FillRule as RFillRule, Path, PathCommand};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::geometry::size::Size;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::{GradientStop, RadialGradient};
use aurea_raster::paint::{LineCap, LineJoin, Paint, PaintStyle};

/// The size of the file at 96 dpi, or `None` when `bytes` is not a WMF or EMF.
///
/// ```
/// assert_eq!(aurea_render::metafile::natural_size(b"not a metafile"), None);
/// ```
pub fn natural_size(bytes: &[u8]) -> Option<Size<u32>> {
    meta::natural_size(bytes).ok().map(Size::from)
}

/// Draws the WMF or EMF in `bytes` into `rect` of `ctx`: shapes as vectors, bitmaps as images and
/// text in the file's font, turned by its escapement. Whatever the canvas has set before, such as
/// a transform or clip, still applies.
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `bytes` is not a metafile or is too damaged to
/// play, or the first error the canvas returned.
pub fn draw(ctx: &mut dyn DrawingContext, bytes: &[u8], rect: Rect) -> AureaResult<()> {
    if !(rect.width > 0.0 && rect.height > 0.0 && rect.width.is_finite() && rect.height.is_finite())
    {
        return Ok(());
    }
    let width = round(rect.width).clamp(1.0, 16384.0);
    let height = round(rect.height).clamp(1.0, 16384.0);
    ctx.save()?;
    let setup = ctx
        .translate(rect.x, rect.y)
        .and_then(|()| ctx.scale(rect.width / width, rect.height / height))
        .and_then(|()| ctx.clip_rect(Rect::new(0.0, 0.0, width, height)));
    let mut target = Canvas {
        ctx,
        clips: 0,
        error: setup.err(),
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let played = meta::play(bytes, &mut target, width as u32, height as u32);
    target.set_clip(&[]);
    let error = target.error;
    let restored = ctx.restore();
    played.map_err(|_| AureaError::ElementOperationFailed)?;
    error.map_or(restored, Err)
}

/// A metafile drawn onto a transparent image of `size` pixels, text left out.
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `bytes` is not a metafile or cannot be drawn.
pub fn rasterize(bytes: &[u8], size: impl Into<Size<u32>>) -> AureaResult<Image> {
    let Size { width, height } = size.into();
    let image = meta::decode_metafile(bytes, width, height, &Limits::default())
        .map_err(|_| AureaError::ElementOperationFailed)?;
    Ok(Image::new(image.width, image.height, image.pixels))
}

struct Canvas<'a> {
    ctx: &'a mut dyn DrawingContext,
    /// Clip levels saved on the canvas for the current clip.
    clips: usize,
    error: Option<AureaError>,
}

/// Most periods a repeating gradient is unrolled into stops.
const MAX_PERIODS: i64 = 128;
/// Furthest first period of the unrolled stops, within what an `f32` counts exactly.
const MAX_FIRST: i64 = 1 << 23;

/// The stops of a ramp repeated or reflected over the periods `first..last`, offsets scaled to
/// 0 to 1 across them.
fn unrolled(g: &Gradient<'_>, first: i64, last: i64) -> Vec<GradientStop> {
    let span = (last - first) as f32;
    let mut out = Vec::new();
    for period in first..last {
        let flip = g.wrap == Wrap::Reflect && period.rem_euclid(2) == 1;
        let at = |t: f32| (period as f32 - first as f32 + if flip { 1.0 - t } else { t }) / span;
        let mut one: Vec<GradientStop> = g
            .stops
            .iter()
            .map(|(t, c)| GradientStop {
                offset: at(*t),
                color: color(*c),
            })
            .collect();
        if flip {
            one.reverse();
        }
        out.extend(one);
    }
    out
}

impl Canvas<'_> {
    /// Fills `path` with a ramp. The ramp is drawn in a space where its axes are the unit
    /// vectors, mapped onto the canvas, so a skewed or elliptic ramp is exact.
    fn gradient(&mut self, path: &Path, g: &Gradient<'_>) {
        let (Some(bounds), false) = (path.bounds(), g.stops.is_empty()) else {
            return;
        };
        let (ax, ay, bx, by) = (g.axis_x.x, g.axis_x.y, g.axis_y.x, g.axis_y.y);
        let det = ax * by - bx * ay;
        if det.abs() < 1e-9 {
            return;
        }
        let unit = |x: f32, y: f32| {
            let (dx, dy) = (x - g.origin.x, y - g.origin.y);
            ((dx * by - dy * bx) / det, (ax * dy - ay * dx) / det)
        };
        let corners = [
            unit(bounds.x, bounds.y),
            unit(bounds.right(), bounds.y),
            unit(bounds.x, bounds.bottom()),
            unit(bounds.right(), bounds.bottom()),
        ];
        let lo = corners
            .iter()
            .fold((f32::MAX, f32::MAX), |m, c| (m.0.min(c.0), m.1.min(c.1)));
        let hi = corners
            .iter()
            .fold((f32::MIN, f32::MIN), |m, c| (m.0.max(c.0), m.1.max(c.1)));
        let rect = Rect::new(lo.0, lo.1, hi.0 - lo.0, hi.1 - lo.1);
        let radial = g.kind == GradientKind::Radial;
        let reach = if radial {
            corners
                .iter()
                .map(|c| sqrt(c.0 * c.0 + c.1 * c.1))
                .fold(0.0, f32::max)
        } else {
            hi.0
        };
        #[allow(clippy::cast_possible_truncation)]
        let (first, last) = if g.wrap == Wrap::Pad {
            (0, 1)
        } else if radial {
            (0, (ceil(reach) as i64).clamp(1, MAX_PERIODS))
        } else {
            // the stops start where the shape does; `a` stays where an f32 holds every integer
            let a = (floor(lo.0) as i64).clamp(-MAX_FIRST, MAX_FIRST);
            let b = (ceil(hi.0) as i64).clamp(a + 1, a + 2 * MAX_PERIODS);
            (a, b)
        };
        let stops = if g.wrap == Wrap::Pad {
            g.stops
                .iter()
                .map(|(t, c)| GradientStop {
                    offset: *t,
                    color: color(*c),
                })
                .collect()
        } else {
            unrolled(g, first, last)
        };
        let map = {
            let mut t = Transform::identity();
            (t.m11, t.m12, t.m21, t.m22) = (ax, ay, bx, by);
            (t.m31, t.m32) = (g.origin.x, g.origin.y);
            t
        };
        let (first, last) = (first as f32, last as f32);
        self.run(|ctx| {
            ctx.save()?;
            let drawn = ctx.clip_path(path).and_then(|()| ctx.transform(map));
            let drawn = drawn.and_then(|()| {
                if radial {
                    let gradient =
                        RadialGradient::new(Point::new(0.0, 0.0), last).with_stops(&stops);
                    ctx.fill_radial_gradient(&gradient, rect)
                } else {
                    ctx.fill_linear_gradient_stops(
                        Point::new(first, 0.0),
                        Point::new(last, 0.0),
                        &stops,
                        rect,
                    )
                }
            });
            ctx.restore()?;
            drawn
        });
    }

    fn run(&mut self, step: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>) {
        if self.error.is_none() {
            self.error = step(&mut *self.ctx).err();
        }
    }
}

fn color(c: [u8; 4]) -> Color {
    Color::rgba(c[0], c[1], c[2], c[3])
}

fn point(p: MetaPoint) -> Point {
    Point::new(p.x, p.y)
}

fn convert(path: &MetaPath) -> Path {
    let commands: Vec<PathCommand> = path
        .segments
        .iter()
        .map(|s| match *s {
            Segment::Move(p) => PathCommand::MoveTo(point(p)),
            Segment::Line(p) => PathCommand::LineTo(point(p)),
            Segment::Cubic(a, b, c) => PathCommand::CubicTo(point(a), point(b), point(c)),
            _ => PathCommand::Close,
        })
        .collect();
    Path {
        commands,
        fill_rule: match path.fill_rule {
            FillRule::NonZero => RFillRule::NonZero,
            _ => RFillRule::EvenOdd,
        },
    }
}

impl MetaTarget for Canvas<'_> {
    fn fill_path(&mut self, path: &MetaPath, paint: &MetaPaint<'_>) {
        let path = convert(path);
        match paint {
            MetaPaint::Solid(c) => {
                let paint = Paint::new().color(color(*c));
                self.run(|ctx| ctx.draw_path(&path, &paint));
            }
            MetaPaint::Tile(tile) => {
                let Some(bounds) = path.bounds() else {
                    return;
                };
                let (tw, th) = (tile.width as usize, tile.height as usize);
                if tw == 0 || th == 0 || tile.rgba.len() < tw * th * 4 {
                    return;
                }
                let x0 = floor(bounds.x).max(-1.0e4);
                let y0 = floor(bounds.y).max(-1.0e4);
                let w = (ceil(bounds.right()).min(1.0e4) - x0).max(1.0);
                let h = (ceil(bounds.bottom()).min(1.0e4) - y0).max(1.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let (iw, ih) = (w as usize, h as usize);
                if iw.saturating_mul(ih) > 1 << 24 {
                    return;
                }
                let mut pixels = Vec::with_capacity(iw * ih * 4);
                #[allow(clippy::cast_possible_truncation)]
                let (ox, oy) = (
                    (x0 - floor(tile.origin.x)) as i64,
                    (y0 - floor(tile.origin.y)) as i64,
                );
                for y in 0..ih as i64 {
                    for x in 0..iw as i64 {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let (tx, ty) = (
                            (x + ox).rem_euclid(tw as i64) as usize,
                            (y + oy).rem_euclid(th as i64) as usize,
                        );
                        pixels.extend_from_slice(&tile.rgba[(ty * tw + tx) * 4..][..4]);
                    }
                }
                #[allow(clippy::cast_possible_truncation)]
                let image = Image::new(iw as u32, ih as u32, pixels);
                self.run(|ctx| {
                    ctx.save()?;
                    let drawn = ctx.clip_path(&path).and_then(|()| {
                        ctx.set_sampling(Sampling::Nearest)?;
                        ctx.draw_image_rect(&image, Rect::new(x0, y0, w, h))
                    });
                    ctx.restore()?;
                    drawn
                });
            }
            MetaPaint::Gradient(g) => self.gradient(&path, g),
            _ => {}
        }
    }

    fn stroke_path(&mut self, path: &MetaPath, stroke: &Stroke) {
        let path = convert(path);
        let mut paint = Paint::new()
            .style(PaintStyle::Stroke)
            .color(color(stroke.color))
            .stroke_width(stroke.width)
            .line_cap(match stroke.cap {
                Cap::Butt => LineCap::Butt,
                Cap::Square => LineCap::Square,
                _ => LineCap::Round,
            })
            .line_join(match stroke.join {
                Join::Miter => LineJoin::Miter,
                Join::Bevel => LineJoin::Bevel,
                _ => LineJoin::Round,
            })
            .miter_limit(stroke.miter_limit);
        if !stroke.dash.is_empty() {
            paint = paint.dash(&stroke.dash, 0.0);
        }
        self.run(|ctx| ctx.draw_path(&path, &paint));
    }

    fn draw_image(&mut self, image: &MetaImage, quad: [MetaPoint; 3], smooth: bool) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let (w, h) = (image.width as f32, image.height as f32);
        let (ax, ay) = (quad[1].x - quad[0].x, quad[1].y - quad[0].y);
        let (bx, by) = (quad[2].x - quad[0].x, quad[2].y - quad[0].y);
        let mut map = Transform::identity();
        map.m11 = ax / w;
        map.m12 = ay / w;
        map.m21 = bx / h;
        map.m22 = by / h;
        map.m31 = quad[0].x;
        map.m32 = quad[0].y;
        let picture = Image::new(image.width, image.height, image.pixels.clone());
        let sampling = if smooth {
            Sampling::Smooth
        } else {
            Sampling::Nearest
        };
        self.run(|ctx| {
            ctx.save()?;
            let drawn = ctx.transform(map).and_then(|()| {
                ctx.set_sampling(sampling)?;
                ctx.draw_image_rect(&picture, Rect::new(0.0, 0.0, w, h))
            });
            ctx.restore()?;
            drawn
        });
    }

    fn draw_text(&mut self, run: &TextRun<'_>) {
        let spec = run.font;
        let mut font =
            Font::new(&spec.face, spec.size.max(1.0)).weight(FontWeight::from_number(spec.weight));
        if spec.italic {
            font = font.style(FontStyle::Italic);
        }
        let text = run.text.to_string();
        let (origin, angle) = (run.origin, spec.angle.to_radians());
        let (halign, valign) = (run.halign, run.valign);
        let (background, ink) = (run.background, color(run.color));
        let advances = run.advances.map(<[f32]>::to_vec);
        let (underline, strikeout, size) = (spec.underline, spec.strikeout, spec.size);
        self.run(|ctx| {
            let metrics = ctx.measure_text(&text, &font)?;
            let width = advances
                .as_ref()
                .map_or(metrics.width, |a| a.iter().sum::<f32>());
            let left = match halign {
                HAlign::Center => -width / 2.0,
                HAlign::Right => -width,
                _ => 0.0,
            };
            let base = match valign {
                VAlign::Baseline => 0.0,
                VAlign::Bottom => -metrics.descent,
                _ => metrics.ascent,
            };
            ctx.save()?;
            ctx.translate(origin.x, origin.y)?;
            ctx.rotate(-angle)?;
            if let Some(bg) = background {
                let rect = Rect::new(
                    left,
                    base - metrics.ascent,
                    width,
                    metrics.ascent + metrics.descent,
                );
                ctx.draw_rect(rect, &Paint::new().color(color(bg)))?;
            }
            let paint = Paint::new().color(ink);
            match &advances {
                Some(advances) => {
                    let mut x = left;
                    let mut buf = [0u8; 4];
                    for (ch, dx) in text.chars().zip(advances) {
                        ctx.draw_text_with_font(
                            ch.encode_utf8(&mut buf),
                            Point::new(x, base),
                            &font,
                            &paint,
                        )?;
                        x += dx;
                    }
                }
                None => ctx.draw_text_with_font(&text, Point::new(left, base), &font, &paint)?,
            }
            let thickness = (size / 14.0).max(1.0);
            if underline {
                let rect = Rect::new(left, base + size * 0.1, width, thickness);
                ctx.draw_rect(rect, &paint)?;
            }
            if strikeout {
                let rect = Rect::new(left, base - size * 0.3, width, thickness);
                ctx.draw_rect(rect, &paint)?;
            }
            ctx.restore()
        });
    }

    fn set_clip(&mut self, clip: &[MetaPath]) {
        while self.clips > 0 {
            self.clips -= 1;
            self.run(|ctx| ctx.restore());
        }
        for part in clip {
            let path = convert(part);
            self.run(|ctx| {
                ctx.save()?;
                ctx.clip_path(&path)
            });
            self.clips += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::cast_possible_truncation)]
    use super::*;
    use crate::CpuRasterizer;

    fn record(function: u16, params: &[i16]) -> Vec<u8> {
        let mut out = (3 + params.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&function.to_le_bytes());
        out.extend(params.iter().flat_map(|p| p.to_le_bytes()));
        out
    }

    /// A placeable 100 by 100 WMF holding `records`.
    fn wmf(records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = 0x9AC6_CDD7_u32.to_le_bytes().to_vec();
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&100_i16.to_le_bytes());
        out.extend_from_slice(&100_i16.to_le_bytes());
        out.extend_from_slice(&96_u16.to_le_bytes());
        out.extend_from_slice(&[0; 6]);
        out.extend_from_slice(&[1, 0, 9, 0, 0, 3]);
        out.extend_from_slice(&[0; 12]);
        for r in records {
            out.extend_from_slice(r);
        }
        out.extend_from_slice(&[3, 0, 0, 0, 0, 0]);
        out
    }

    #[test]
    fn a_metafile_fills_the_rect_it_is_given() {
        let file = wmf(&[
            record(0x02FC, &[0, 0x00FF, 0, 0]),
            record(0x012D, &[0]),
            record(0x041B, &[100, 100, 0, 0]),
        ]);
        assert_eq!(natural_size(&file), Some(Size::new(100, 100)));
        let frame = CpuRasterizer::offscreen((40, 20), 1.0, |ctx| {
            draw(ctx, &file, Rect::new(10.0, 0.0, 20.0, 20.0))
        })
        .unwrap();
        let at = |x: usize, y: usize| frame.rgba[(y * 40 + x) * 4..][..4].to_vec();
        assert_eq!(at(20, 10), [255, 0, 0, 255]);
        assert_eq!(at(5, 10)[3], 0, "left of the rect stays clear");
        assert_eq!(at(35, 10)[3], 0, "right of the rect stays clear");
    }

    fn raw(function: u16, bytes: &[u8]) -> Vec<u8> {
        let mut out = (3 + bytes.len() as u32 / 2).to_le_bytes().to_vec();
        out.extend_from_slice(&function.to_le_bytes());
        out.extend_from_slice(bytes);
        out
    }

    #[test]
    fn text_comes_out_as_ink() {
        // a 40 px font by size alone: height, width, escapement, orientation, weight, then the
        // flag bytes and the 32-byte face name
        let mut font = Vec::new();
        for v in [-40_i16, 0, 0, 0, 400] {
            font.extend_from_slice(&v.to_le_bytes());
        }
        font.extend_from_slice(&[0; 8 + 32]);
        let mut text = 2_i16.to_le_bytes().to_vec();
        text.extend_from_slice(b"HI");
        text.extend_from_slice(&60_i16.to_le_bytes());
        text.extend_from_slice(&10_i16.to_le_bytes());
        let file = wmf(&[
            raw(0x02FB, &font),
            record(0x012D, &[0]),
            record(0x012E, &[24]),
            raw(0x0521, &text),
        ]);
        let frame = CpuRasterizer::offscreen((100, 100), 1.0, |ctx| {
            ctx.clear(Color::rgb(255, 255, 255))?;
            draw(ctx, &file, Rect::new(0.0, 0.0, 100.0, 100.0))
        })
        .unwrap();
        let dark = frame.rgba.chunks(4).filter(|p| p[0] < 128).count();
        assert!(dark > 20, "{dark} dark pixels");
    }

    /// A 100 by 100 pixel EMF holding one EMF+ comment with `records`.
    fn emf_plus(records: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&88u32.to_le_bytes());
        for v in [0, 0, 99, 99, 0, 0, 1000, 1000] {
            out.extend_from_slice(&i32::to_le_bytes(v));
        }
        out.extend_from_slice(&0x464D_4520_u32.to_le_bytes());
        out.extend_from_slice(&0x0001_0000_u32.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        for v in [0, 0, 0, 0, 1000, 1000, 100, 100] {
            out.extend_from_slice(&i32::to_le_bytes(v));
        }
        let mut body = ((records.len() + 4) as u32).to_le_bytes().to_vec();
        body.extend_from_slice(&0x2B46_4D45_u32.to_le_bytes());
        body.extend_from_slice(records);
        out.extend_from_slice(&70u32.to_le_bytes());
        out.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&[
            14, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 20, 0, 0, 0,
        ]);
        out
    }

    fn plus_record(ty: u16, flags: u16, data: &[u8]) -> Vec<u8> {
        let mut out = ty.to_le_bytes().to_vec();
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&((12 + data.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn an_emf_plus_linear_gradient_ramps_across_its_rect() {
        let floats = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let mut brush = 0xDBC0_1002_u32.to_le_bytes().to_vec();
        brush.extend_from_slice(&4u32.to_le_bytes());
        brush.extend_from_slice(&[0; 8]); // flags, wrap mode
        brush.extend_from_slice(&floats(&[0.0, 0.0, 100.0, 100.0]));
        // red, then blue, as blue-first ARGB
        for c in [[0u8, 0, 255, 255], [255, 0, 0, 255], [0; 4], [0; 4]] {
            brush.extend_from_slice(&c);
        }
        let mut fill = 0u32.to_le_bytes().to_vec();
        fill.extend_from_slice(&1u32.to_le_bytes());
        fill.extend_from_slice(&floats(&[0.0, 0.0, 100.0, 100.0]));
        let mut records = plus_record(
            0x4001,
            0,
            &[2, 0x10, 0xC0, 0xDB, 1, 0, 0, 0, 96, 0, 0, 0, 96, 0, 0, 0],
        );
        records.extend(plus_record(0x4008, 0x0100, &brush));
        records.extend(plus_record(0x400A, 0, &fill));
        let file = emf_plus(&records);
        let frame = CpuRasterizer::offscreen((100, 100), 1.0, |ctx| {
            draw(ctx, &file, Rect::new(0.0, 0.0, 100.0, 100.0))
        })
        .unwrap();
        let at = |x: usize| frame.rgba[(50 * 100 + x) * 4..][..4].to_vec();
        let (left, right) = (at(4), at(95));
        assert!(left[0] > 200 && left[2] < 60, "{left:?}");
        assert!(right[2] > 200 && right[0] < 60, "{right:?}");
    }

    #[test]
    fn a_repeating_gradient_far_from_its_origin_still_draws() {
        let floats = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let mut brush = 0xDBC0_1002_u32.to_le_bytes().to_vec();
        brush.extend_from_slice(&4u32.to_le_bytes());
        brush.extend_from_slice(&[0; 8]); // flags, tile wrap mode
        brush.extend_from_slice(&floats(&[0.0, 0.0, 0.5, 100.0]));
        for c in [[0u8, 0, 255, 255], [255, 0, 0, 255], [0; 4], [0; 4]] {
            brush.extend_from_slice(&c);
        }
        let mut fill = 0u32.to_le_bytes().to_vec();
        fill.extend_from_slice(&1u32.to_le_bytes());
        // 140 widths from the origin
        fill.extend_from_slice(&floats(&[70.0, 0.0, 10.0, 100.0]));
        let mut records = plus_record(
            0x4001,
            0,
            &[2, 0x10, 0xC0, 0xDB, 1, 0, 0, 0, 96, 0, 0, 0, 96, 0, 0, 0],
        );
        records.extend(plus_record(0x4008, 0x0100, &brush));
        records.extend(plus_record(0x400A, 0, &fill));
        let file = emf_plus(&records);
        let frame = CpuRasterizer::offscreen((100, 100), 1.0, |ctx| {
            draw(ctx, &file, Rect::new(0.0, 0.0, 100.0, 100.0))
        })
        .unwrap();
        assert_eq!(frame.rgba[(50 * 100 + 75) * 4 + 3], 255);
    }
}
