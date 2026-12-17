//! A [`MetaTarget`] that draws on a CPU pixel buffer with `aurea-raster`.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use super::target::{
    Cap, FillRule, Gradient, GradientKind, Join, MetaTarget, Paint, Path, Point, Rgba, Segment,
    Stroke, Tile, Wrap,
};
use crate::{Error, Image, Limits};
use alloc::vec::Vec;
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::{FillRule as RFillRule, Path as RPath, PathCommand};
use aurea_raster::geometry::point::Point as RPoint;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::image::{Image as RImage, Sampling};
use aurea_raster::math::double::sqrt;
use aurea_raster::math::floor;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::{BlendMode, Dash, LineCap, LineJoin};
use aurea_raster::raster::band::Band;
use aurea_raster::raster::blend::BlendSpace;
use aurea_raster::raster::blend::blend_pixel;
use aurea_raster::raster::fill::{PathScratch, fill_path};
use aurea_raster::raster::image::{ImageScratch, draw_quad};
use aurea_raster::raster::stroke::{StrokeStyle, outline_path};
use core::mem::take;

/// Draws a metafile onto a transparent RGBA canvas, anti-aliased. Text is not drawn: the raster
/// target has no font source, so a run leaves no mark. Use the vector path in `aurea-render` for
/// text.
///
/// Clips that are pixel-aligned rectangles cost nothing; any other clip keeps a coverage mask
/// and each draw goes through a scratch layer.
pub struct RasterTarget {
    width: u32,
    height: u32,
    buf: Vec<u32>,
    layer: Vec<u32>,
    clip: ClipBox,
    mask: Option<Vec<u8>>,
    paths: PathScratch,
    images: ImageScratch,
}

impl RasterTarget {
    /// A transparent canvas of `width` by `height`, under `limits`.
    ///
    /// # Errors
    ///
    /// [`Error::TooLarge`] past the limits, [`Error::Damaged`] for a zero side.
    pub fn new(width: u32, height: u32, limits: &Limits) -> Result<Self, Error> {
        let bytes = limits.rgba_len(width, height)?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(bytes / 4)
            .map_err(|_| Error::TooLarge)?;
        buf.resize(bytes / 4, 0);
        Ok(Self {
            width,
            height,
            buf,
            layer: Vec::new(),
            clip: ClipBox::surface(width, height),
            mask: None,
            paths: PathScratch::default(),
            images: ImageScratch::default(),
        })
    }

    /// The canvas as straight RGBA8.
    #[must_use]
    pub fn into_image(self) -> Image {
        let mut pixels = Vec::with_capacity(self.buf.len() * 4);
        for p in &self.buf {
            pixels.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]);
        }
        Image {
            width: self.width,
            height: self.height,
            pixels,
        }
    }

    /// Runs `draw` against the canvas, or against a scratch layer composed through the clip mask.
    fn paint(
        &mut self,
        draw: impl FnOnce(&mut Band<'_>, u32, ClipBox, &mut PathScratch, &mut ImageScratch),
    ) {
        let w = self.width;
        let Some(mask) = &self.mask else {
            draw(
                &mut Band::whole(&mut self.buf),
                w,
                self.clip,
                &mut self.paths,
                &mut self.images,
            );
            return;
        };
        self.layer.clear();
        self.layer.resize(self.buf.len(), 0);
        draw(
            &mut Band::whole(&mut self.layer),
            w,
            self.clip,
            &mut self.paths,
            &mut self.images,
        );
        compose(&self.layer, mask, &mut self.buf, w, self.clip, |_, _, s| s);
    }

    fn fill_solid(&mut self, path: &RPath, c: [u8; 4]) {
        let color = Color::rgba(c[0], c[1], c[2], c[3]);
        self.paint(|band, w, clip, paths, _| {
            fill_path(path, color, BlendMode::Normal, band, w, clip, paths);
        });
    }

    fn fill_tile(&mut self, path: &RPath, tile: &Tile<'_>) {
        if tile.width == 0
            || tile.height == 0
            || tile.rgba.len() < tile.width as usize * tile.height as usize * 4
        {
            return;
        }
        let w = self.width;
        self.layer.clear();
        self.layer.resize(self.buf.len(), 0);
        fill_path(
            path,
            Color::rgb(255, 255, 255),
            BlendMode::Normal,
            &mut Band::whole(&mut self.layer),
            w,
            self.clip,
            &mut self.paths,
        );
        let (ox, oy) = (floor(tile.origin.x) as i64, floor(tile.origin.y) as i64);
        let (tw, th) = (i64::from(tile.width), i64::from(tile.height));
        let pick = |x: u32, y: u32, s: u32| {
            let tx = (i64::from(x) - ox).rem_euclid(tw) as usize;
            let ty = (i64::from(y) - oy).rem_euclid(th) as usize;
            let t = &tile.rgba[(ty * tw as usize + tx) * 4..][..4];
            let a = (u32::from(t[3]) * (s >> 24) + 127) / 255;
            (a << 24) | (u32::from(t[0]) << 16) | (u32::from(t[1]) << 8) | u32::from(t[2])
        };
        match &self.mask {
            Some(mask) => compose(&self.layer, mask, &mut self.buf, w, self.clip, pick),
            None => {
                compose_unmasked(&self.layer, &mut self.buf, w, self.clip, pick);
            }
        }
    }

    fn fill_gradient(&mut self, path: &RPath, g: &Gradient<'_>) {
        if g.stops.is_empty() {
            return;
        }
        let w = self.width;
        self.layer.clear();
        self.layer.resize(self.buf.len(), 0);
        fill_path(
            path,
            Color::rgb(255, 255, 255),
            BlendMode::Normal,
            &mut Band::whole(&mut self.layer),
            w,
            self.clip,
            &mut self.paths,
        );
        let (ax, ay) = (f64::from(g.axis_x.x), f64::from(g.axis_x.y));
        let (bx, by) = (f64::from(g.axis_y.x), f64::from(g.axis_y.y));
        let det = ax * by - bx * ay;
        let (ox, oy) = (f64::from(g.origin.x), f64::from(g.origin.y));
        let flat = det.abs() < 1e-12;
        let last = g.stops.last().map_or([0; 4], |s| s.1);
        let pick = |x: u32, y: u32, s: u32| {
            let c = if flat {
                last
            } else {
                let (dx, dy) = (f64::from(x) + 0.5 - ox, f64::from(y) + 0.5 - oy);
                let a = (dx * by - dy * bx) / det;
                let t = match g.kind {
                    GradientKind::Radial => {
                        let b = (ax * dy - ay * dx) / det;
                        sqrt(a * a + b * b)
                    }
                    _ => a,
                };
                ramp(g.stops, g.wrap, t as f32)
            };
            let a = (u32::from(c[3]) * (s >> 24) + 127) / 255;
            (a << 24) | (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2])
        };
        match &self.mask {
            Some(mask) => compose(&self.layer, mask, &mut self.buf, w, self.clip, pick),
            None => compose_unmasked(&self.layer, &mut self.buf, w, self.clip, pick),
        }
    }
}

/// The colour at offset `t` of a ramp.
fn ramp(stops: &[(f32, Rgba)], wrap: Wrap, t: f32) -> Rgba {
    let t = match wrap {
        Wrap::Repeat => t - floor(t),
        Wrap::Reflect => {
            let u = t - 2.0 * floor(t / 2.0);
            if u > 1.0 { 2.0 - u } else { u }
        }
        _ => t,
    };
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    if t.is_nan() || t <= first.0 {
        return first.1;
    }
    if t >= last.0 {
        return last.1;
    }
    for pair in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (pair[0], pair[1]);
        if t <= t1 {
            let k = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
            let mix = |i: usize| {
                (f32::from(c0[i]) + (f32::from(c1[i]) - f32::from(c0[i])) * k + 0.5) as u8
            };
            return [mix(0), mix(1), mix(2), mix(3)];
        }
    }
    last.1
}

fn convert(path: &Path) -> RPath {
    let p = |p: Point| RPoint::new(p.x, p.y);
    RPath {
        commands: path
            .segments
            .iter()
            .map(|s| match *s {
                Segment::Move(a) => PathCommand::MoveTo(p(a)),
                Segment::Line(a) => PathCommand::LineTo(p(a)),
                Segment::Cubic(a, b, c) => PathCommand::CubicTo(p(a), p(b), p(c)),
                Segment::Close => PathCommand::Close,
            })
            .collect(),
        fill_rule: match path.fill_rule {
            FillRule::NonZero => RFillRule::NonZero,
            _ => RFillRule::EvenOdd,
        },
    }
}

/// The rectangle a four-corner path with axis-aligned edges covers.
fn as_rect(path: &Path) -> Option<Rect> {
    let pts: Vec<Point> = path
        .segments
        .iter()
        .filter_map(|s| match s {
            Segment::Move(p) | Segment::Line(p) => Some(*p),
            _ => None,
        })
        .collect();
    let closes = path.segments.last() == Some(&Segment::Close);
    if pts.len() != 4 || !closes || path.segments.len() != 5 {
        return None;
    }
    let same = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let across = same(pts[0].y, pts[1].y)
        && same(pts[1].x, pts[2].x)
        && same(pts[2].y, pts[3].y)
        && same(pts[3].x, pts[0].x);
    let down = same(pts[0].x, pts[1].x)
        && same(pts[1].y, pts[2].y)
        && same(pts[2].x, pts[3].x)
        && same(pts[3].y, pts[0].y);
    if !(across || down) {
        return None;
    }
    let (x0, x1) = (pts[0].x.min(pts[2].x), pts[0].x.max(pts[2].x));
    let (y0, y1) = (pts[0].y.min(pts[2].y), pts[0].y.max(pts[2].y));
    Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// Blends `layer` onto `buf` where `mask` lets it through. `pick` may recolour a layer pixel,
/// given its position and value.
fn compose(
    layer: &[u32],
    mask: &[u8],
    buf: &mut [u32],
    w: u32,
    clip: ClipBox,
    pick: impl Fn(u32, u32, u32) -> u32,
) {
    for y in clip.y0..clip.y1 {
        for x in clip.x0..clip.x1.min(w) {
            let i = y as usize * w as usize + x as usize;
            let (Some(&s), Some(&m), Some(d)) = (layer.get(i), mask.get(i), buf.get_mut(i)) else {
                continue;
            };
            if s >> 24 == 0 || m == 0 {
                continue;
            }
            let s = pick(x, y, s);
            let a = ((s >> 24) * u32::from(m) + 127) / 255;
            *d = blend_pixel(
                (a << 24) | (s & 0x00FF_FFFF),
                *d,
                BlendMode::Normal,
                BlendSpace::Srgb,
            );
        }
    }
}

fn compose_unmasked(
    layer: &[u32],
    buf: &mut [u32],
    w: u32,
    clip: ClipBox,
    pick: impl Fn(u32, u32, u32) -> u32,
) {
    for y in clip.y0..clip.y1 {
        for x in clip.x0..clip.x1.min(w) {
            let i = y as usize * w as usize + x as usize;
            let (Some(&s), Some(d)) = (layer.get(i), buf.get_mut(i)) else {
                continue;
            };
            if s >> 24 == 0 {
                continue;
            }
            *d = blend_pixel(pick(x, y, s), *d, BlendMode::Normal, BlendSpace::Srgb);
        }
    }
}

impl MetaTarget for RasterTarget {
    fn fill_path(&mut self, path: &Path, paint: &Paint<'_>) {
        let rpath = convert(path);
        match paint {
            Paint::Solid(c) => self.fill_solid(&rpath, *c),
            Paint::Tile(t) => self.fill_tile(&rpath, t),
            Paint::Gradient(g) => self.fill_gradient(&rpath, g),
        }
    }

    fn stroke_path(&mut self, path: &Path, stroke: &Stroke) {
        let rpath = convert(path);
        let style = StrokeStyle {
            half: (stroke.width / 2.0).max(0.05),
            cap: match stroke.cap {
                Cap::Butt => LineCap::Butt,
                Cap::Square => LineCap::Square,
                _ => LineCap::Round,
            },
            join: match stroke.join {
                Join::Miter => LineJoin::Miter,
                Join::Bevel => LineJoin::Bevel,
                _ => LineJoin::Round,
            },
            miter_limit: stroke.miter_limit.max(1.0),
            dash: if stroke.dash.is_empty() {
                None
            } else {
                Dash::new(&stroke.dash, 0.0)
            },
        };
        let c = stroke.color;
        let color = Color::rgba(c[0], c[1], c[2], c[3]);
        self.paint(|band, w, clip, paths, _| {
            let commands = take(&mut paths.outline);
            let outline = outline_path(&rpath, &style, commands, &mut paths.stroke);
            fill_path(&outline, color, BlendMode::Normal, band, w, clip, paths);
            paths.outline = outline.commands;
        });
    }

    fn draw_image(&mut self, image: &Image, quad: [Point; 3], smooth: bool) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let raster = RImage::new(image.width, image.height, image.pixels.clone());
        let q = quad.map(|p| RPoint::new(p.x, p.y));
        let fourth = RPoint::new(q[1].x + q[2].x - q[0].x, q[1].y + q[2].y - q[0].y);
        let xs = [q[0].x, q[1].x, q[2].x, fourth.x];
        let ys = [q[0].y, q[1].y, q[2].y, fourth.y];
        let min = |v: &[f32; 4]| v.iter().copied().fold(f32::MAX, f32::min);
        let max = |v: &[f32; 4]| v.iter().copied().fold(f32::MIN, f32::max);
        let bounds = Rect::new(min(&xs), min(&ys), max(&xs) - min(&xs), max(&ys) - min(&ys));
        let src = Rect::new(0.0, 0.0, image.width as f32, image.height as f32);
        let sampling = if smooth {
            Sampling::Smooth
        } else {
            Sampling::Nearest
        };
        self.paint(|band, w, clip, _, scratch| {
            draw_quad(
                &raster,
                src,
                q,
                bounds,
                sampling,
                BlendMode::Normal,
                1.0,
                band,
                scratch,
                true,
                w,
                clip,
            );
        });
    }

    fn set_clip(&mut self, clip: &[Path]) {
        self.clip = ClipBox::surface(self.width, self.height);
        self.mask = None;
        let w = self.width;
        for part in clip {
            if let Some(r) = as_rect(part) {
                self.clip = self.clip.intersect(r);
                continue;
            }
            self.layer.clear();
            self.layer.resize(self.buf.len(), 0);
            fill_path(
                &convert(part),
                Color::rgb(255, 255, 255),
                BlendMode::Normal,
                &mut Band::whole(&mut self.layer),
                w,
                ClipBox::surface(self.width, self.height),
                &mut self.paths,
            );
            let mask = self
                .mask
                .get_or_insert_with(|| alloc::vec![255u8; self.layer.len()]);
            for (m, l) in mask.iter_mut().zip(&self.layer) {
                *m = ((u32::from(*m) * (l >> 24) + 127) / 255) as u8;
            }
        }
    }
}
