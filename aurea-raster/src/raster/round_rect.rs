//! Rounded rectangles, filled or stroked, antialiased analytically.

use core::f32::consts::SQRT_2;
use core::ops::Range;

use crate::clip::ClipBox;
use crate::geometry::rect::Rect;
use crate::math::{ceil, exp, floor, round, sqrt};
use crate::numeric::f32_to_i32_clamped;
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::Paint;
use crate::paint::PaintStyle;
use crate::paint::color::Color;
use crate::raster::band::Band;
use crate::raster::blend::{BlendSpace, ConstSrc, blend_pixel};

/// Fills or strokes a rounded rectangle with `paint`, blended with `mode`, inside `clip`.
/// `radius` is kept to half the shorter side. A stroke is centred on the edge. Dashes, caps and
/// joins are not drawn here: check
/// [`Paint::needs_path_stroke`](crate::paint::Paint::needs_path_stroke) first.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::Paint;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::round_rect;
///
/// let (w, h) = (8, 8);
/// let mut buf = vec![0u32; 64];
/// let paint = Paint::new().color(Color::rgb(0, 0, 255));
/// round_rect::draw(
///     Rect::new(0.0, 0.0, 8.0, 8.0),
///     3.0,
///     &paint,
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     w,
///     ClipBox::surface(w, h),
/// );
/// assert_eq!(buf[3 * 8 + 3], 0xff00_00ff, "the middle is solid");
/// assert!(buf[0] >> 24 < 0xff, "the rounded corner is not");
/// ```
pub fn draw(
    rect: Rect,
    radius: f32,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
) {
    if clip.is_empty() || rect.width <= 0.0 || rect.height <= 0.0 || paint.brush.color().a == 0 {
        return;
    }
    let shape = Shape::new(rect, radius);
    let mut px = Pixels::new(buf, bw, clip, paint.brush.color(), mode);
    match paint.style {
        PaintStyle::Fill => fill(&shape, &mut px),
        PaintStyle::Stroke if paint.stroke_width > 0.0 => {
            stroke(&shape, paint.stroke_width / 2.0, &mut px);
        }
        PaintStyle::Stroke => {}
    }
}

#[allow(clippy::too_many_arguments)]
/// Draws a blurred shadow of a rounded rectangle, blended with `mode`, inside `clip`. `blur`
/// softens the edge; 0 or less gives a hard one. `radius` is kept to half the shorter side.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::round_rect;
///
/// let (w, h) = (8, 8);
/// let mut buf = vec![0u32; 64];
/// round_rect::shadow(
///     Rect::new(2.0, 2.0, 4.0, 4.0),
///     0.0,
///     0.0,
///     Color::rgb(0, 0, 0),
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     w,
///     ClipBox::surface(w, h),
/// );
/// assert_eq!(buf[2 * 8 + 2], 0xff00_0000, "inside the rect, with no blur");
/// assert_eq!(buf[0], 0);
/// ```
pub fn shadow(
    rect: Rect,
    radius: f32,
    blur: f32,
    color: Color,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
) {
    if clip.is_empty() || rect.width <= 0.0 || rect.height <= 0.0 || color.a == 0 {
        return;
    }
    let shape = Shape::new(rect, radius);
    let mut px = Pixels::new(buf, bw, clip, color, mode);
    if blur <= 0.0 {
        fill(&shape, &mut px);
        return;
    }
    let reach = blur * 3.0;
    let edge = Gaussian::new(blur, reach);
    // Rows clear of the corners reach the edge only along x, so their coverage is one row's,
    // worked out once.
    let mut sides: Option<Sides> = None;
    for y in rows(&shape, reach, px.clip) {
        let cy = y as f32 + 0.5;
        let qy = shape.row_q(cy);
        let Some(outer) = shape.outer_half(qy, reach) else {
            continue;
        };
        let span = columns(&shape, outer, px.clip, false);
        let solid = deep_run(&shape, y, reach, px.clip, true);
        if qy <= (shape.r - reach).min(0.0) {
            let sides = sides.get_or_insert_with(|| Sides::new(&shape, span, solid, cy, &edge));
            if sides.fits {
                sides.put(y, &mut px);
                continue;
            }
        }
        row(&shape, y, span, solid, &mut px, |d| edge.at(d));
    }
}

/// Widest edge band [`Sides`] keeps; wider shadows work each pixel out.
const SIDE: usize = 256;

/// The coverage of a shadow's left and right edge bands on rows clear of its corners, where it
/// depends on the column alone. The solid run lies between them.
struct Sides {
    left: (i32, i32),
    right: (i32, i32),
    cover: [[f32; SIDE]; 2],
    fits: bool,
}

impl Sides {
    fn new(shape: &Shape, (lo, hi): (i32, i32), solid: Run, cy: f32, edge: &Gaussian) -> Self {
        let s0 = solid.from.clamp(lo, hi);
        let s1 = solid.to.clamp(lo, hi).max(s0);
        let (left, right) = ((lo, s0), (s1, hi));
        let width = |(a, b): (i32, i32)| usize::try_from(b - a).unwrap_or(usize::MAX);
        let fits = width(left) <= SIDE && width(right) <= SIDE;
        let mut cover = [[0.0; SIDE]; 2];
        if fits {
            for (side, (a, b)) in cover.iter_mut().zip([left, right]) {
                for (c, x) in side.iter_mut().zip(a..b) {
                    *c = edge.at(shape.distance(x as f32 + 0.5, cy));
                }
            }
        }
        Self {
            left,
            right,
            cover,
            fits,
        }
    }

    fn put(&self, y: u32, px: &mut Pixels<'_, '_>) {
        for (side, (a, b)) in self.cover.iter().zip([self.left, self.right]) {
            for (&c, x) in side.iter().zip(a..b) {
                px.put(x, y, c);
            }
        }
        px.span_at(y, self.left.1, self.right.0, 1.0);
    }
}

/// Samples in [`Gaussian`]: linear reads between them stay within 1e-4 of [`shadow_coverage`].
const EDGE_SAMPLES: usize = 256;

/// [`shadow_coverage`] for one blur, sampled across its reach, so a pixel costs a lerp instead
/// of an `exp`.
struct Gaussian {
    from: f32,
    per: f32,
    samples: [f32; EDGE_SAMPLES + 1],
}

impl Gaussian {
    fn new(blur: f32, reach: f32) -> Self {
        let step = 2.0 * reach / EDGE_SAMPLES as f32;
        let mut samples = [0.0; EDGE_SAMPLES + 1];
        for (i, v) in samples.iter_mut().enumerate() {
            *v = shadow_coverage(i as f32 * step - reach, blur);
        }
        Self {
            from: -reach,
            per: 1.0 / step,
            samples,
        }
    }

    fn at(&self, d: f32) -> f32 {
        let t = ((d - self.from) * self.per).clamp(0.0, EDGE_SAMPLES as f32);
        let i = usize::try_from(f32_to_u32_clamped(t)).map_or(0, |i| i.min(EDGE_SAMPLES - 1));
        let f = t - i as f32;
        self.samples[i] + (self.samples[i + 1] - self.samples[i]) * f
    }
}

/// Coverage of a Gaussian blur edge at signed distance `d`, for a blur of `blur`.
///
/// ```
/// use aurea_raster::raster::round_rect::shadow_coverage;
///
/// assert!((shadow_coverage(0.0, 2.0) - 0.5).abs() < 1e-3);
/// assert!(shadow_coverage(-10.0, 1.0) > 0.99);
/// ```
///
/// ```
/// use aurea_raster::raster::round_rect::shadow_coverage;
///
/// assert!((shadow_coverage(0.0, 2.0) - 0.5).abs() < 1e-3);
/// assert!(shadow_coverage(-10.0, 1.0) > 0.99);
/// ```
pub fn shadow_coverage(d: f32, blur: f32) -> f32 {
    let x = d.abs() / (blur * SQRT_2);
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    let tail = 0.5 * poly * exp(-x * x);
    if d < 0.0 { 1.0 - tail } else { tail }
}

#[derive(Clone, Copy, Debug)]
struct Shape {
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
}

impl Shape {
    fn new(rect: Rect, radius: f32) -> Self {
        let (hx, hy) = (rect.width / 2.0, rect.height / 2.0);
        Self {
            cx: rect.x + hx,
            cy: rect.y + hy,
            hx,
            hy,
            r: radius.max(0.0).min(hx).min(hy),
        }
    }

    fn distance(&self, x: f32, y: f32) -> f32 {
        let qx = (x - self.cx).abs() - (self.hx - self.r);
        let qy = (y - self.cy).abs() - (self.hy - self.r);
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        let outside = sqrt(ox * ox + oy * oy);
        let inside = qx.max(qy).min(0.0);
        outside + inside - self.r
    }

    fn row_q(&self, y: f32) -> f32 {
        (y - self.cy).abs() - (self.hy - self.r)
    }

    fn outer_half(&self, qy: f32, k: f32) -> Option<f32> {
        let qy = qy.max(0.0);
        let reach = self.r + k;
        if reach <= 0.0 || qy >= reach {
            return None;
        }
        Some(self.hx - self.r + sqrt(reach * reach - qy * qy))
    }

    fn inner_half(&self, qy: f32, k: f32) -> Option<f32> {
        if qy <= 0.0 {
            return (qy <= self.r - k && self.hx > k).then_some(self.hx - k);
        }
        let reach = self.r - k;
        if reach <= 0.0 || qy >= reach {
            return None;
        }
        Some(self.hx - self.r + sqrt(reach * reach - qy * qy))
    }
}

fn fill_coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn stroke_coverage(d: f32, half: f32) -> f32 {
    let t = d.abs();
    ((t + 0.5).min(half) - (t - 0.5).max(-half)).clamp(0.0, 1.0)
}

fn rows(shape: &Shape, k: f32, clip: ClipBox) -> Range<u32> {
    let top = f32_to_u32_clamped(floor(shape.cy - shape.hy - k)).max(clip.y0);
    let bottom = f32_to_u32_clamped(ceil(shape.cy + shape.hy + k)).min(clip.y1);
    top..bottom.max(top)
}

fn columns(shape: &Shape, half: f32, clip: ClipBox, fully: bool) -> (i32, i32) {
    let (lo, hi) = if fully {
        (
            ceil(shape.cx - half - 0.5),
            floor(shape.cx + half - 0.5) + 1.0,
        )
    } else {
        (floor(shape.cx - half - 0.5), ceil(shape.cx + half + 0.5))
    };
    let left = i32::try_from(clip.x0).unwrap_or(i32::MAX);
    let right = i32::try_from(clip.x1).unwrap_or(i32::MAX);
    let from = f32_to_i32_clamped(lo).clamp(left, right);
    let to = f32_to_i32_clamped(hi).clamp(left, right);
    (from, to.max(from))
}

#[derive(Clone, Copy)]
struct Run {
    from: i32,
    to: i32,
    solid: bool,
}

fn row(
    shape: &Shape,
    y: u32,
    (xa, xb): (i32, i32),
    known: Run,
    px: &mut Pixels<'_, '_>,
    cover: impl Fn(f32) -> f32,
) {
    let cy = y as f32 + 0.5;
    let qy = shape.row_q(cy);
    let mut segments = [(xa, xb), (xb, xb)];
    if qy > 0.0 {
        let (m0, m1) = columns(shape, shape.hx - shape.r, px.clip, true);
        let (m0, m1) = (m0.clamp(xa, xb), m1.clamp(xa, xb).max(m0.clamp(xa, xb)));
        px.span_at(y, m0, m1, cover(qy - shape.r));
        segments = [(xa, m0), (m1, xb)];
    }
    for (lo, hi) in segments {
        let s0 = known.from.clamp(lo, hi);
        let s1 = known.to.clamp(lo, hi).max(s0);
        for x in (lo..s0).chain(s1..hi) {
            px.put(x, y, cover(shape.distance(x as f32 + 0.5, cy)));
        }
        if known.solid {
            px.span_at(y, s0, s1, 1.0);
        }
    }
}

fn deep_run(shape: &Shape, y: u32, k: f32, clip: ClipBox, solid: bool) -> Run {
    let qy = shape.row_q(y as f32 + 0.5);
    match shape.inner_half(qy, k) {
        Some(inner) => {
            let (from, to) = columns(shape, inner, clip, true);
            Run { from, to, solid }
        }
        None => Run {
            from: 0,
            to: 0,
            solid,
        },
    }
}

fn fill(shape: &Shape, px: &mut Pixels<'_, '_>) {
    for y in rows(shape, 0.5, px.clip) {
        let Some(outer) = shape.outer_half(shape.row_q(y as f32 + 0.5), 0.5) else {
            continue;
        };
        let span = columns(shape, outer, px.clip, false);
        let solid = deep_run(shape, y, 0.5, px.clip, true);
        row(shape, y, span, solid, px, fill_coverage);
    }
}

fn stroke(shape: &Shape, half: f32, px: &mut Pixels<'_, '_>) {
    let reach = half + 0.5;
    for y in rows(shape, reach, px.clip) {
        let Some(outer) = shape.outer_half(shape.row_q(y as f32 + 0.5), reach) else {
            continue;
        };
        let span = columns(shape, outer, px.clip, false);
        let hole = deep_run(shape, y, reach, px.clip, false);
        row(shape, y, span, hole, px, |d| stroke_coverage(d, half));
    }
}

struct Pixels<'a, 'b> {
    buf: &'a mut Band<'b>,
    bw: u32,
    clip: ClipBox,
    color: Color,
    mode: BlendMode,
    full: u32,
    space: BlendSpace,
    src: Option<ConstSrc>,
}

impl<'a, 'b> Pixels<'a, 'b> {
    fn new(buf: &'a mut Band<'b>, bw: u32, clip: ClipBox, color: Color, mode: BlendMode) -> Self {
        let full = (u32::from(color.a) << 24)
            | (u32::from(color.r) << 16)
            | (u32::from(color.g) << 8)
            | u32::from(color.b);
        let space = buf.space();
        Self {
            buf,
            bw,
            clip,
            color,
            mode,
            full,
            space,
            src: (mode == BlendMode::Normal).then(|| ConstSrc::new(full, space)),
        }
    }

    fn index(&self, x: i32, y: u32) -> Option<usize> {
        if !self.clip.contains(x, i32::try_from(y).ok()?) {
            return None;
        }
        let idx = usize::try_from(y * self.bw + x.unsigned_abs()).ok()?;
        (idx < self.buf.len()).then_some(idx)
    }

    fn put(&mut self, x: i32, y: u32, cov: f32) {
        if cov <= 0.0 {
            return;
        }
        let Some(idx) = self.index(x, y) else {
            return;
        };
        let alpha = f32_to_u32_clamped(round(f32::from(self.color.a) * cov));
        let dst = self.buf[idx];
        self.buf[idx] = match self.src {
            Some(_) if alpha == 255 => self.full,
            Some(src) => src.over_at_alpha(dst, alpha),
            None => {
                let c = (alpha << 24) | (self.full & 0x00FF_FFFF);
                blend_pixel(c, dst, self.mode, self.space)
            }
        };
    }

    fn span_at(&mut self, y: u32, xa: i32, xb: i32, cov: f32) {
        if xa >= xb || cov <= 0.0 {
            return;
        }
        let (Some(start), Some(last)) = (self.index(xa, y), self.index(xb - 1, y)) else {
            for x in xa..xb {
                self.put(x, y, cov);
            }
            return;
        };
        let alpha = f32_to_u32_clamped(round(f32::from(self.color.a) * cov.min(1.0)));
        let row = &mut self.buf[start..=last];
        match self.src {
            Some(_) if alpha == 255 => row.fill(self.full),
            Some(src) => src.over_span_at_alpha(row, alpha),
            None => {
                let c = (alpha << 24) | (self.full & 0x00FF_FFFF);
                for p in row {
                    *p = blend_pixel(c, *p, self.mode, self.space);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::{vec, vec::Vec};
    use core::f32::consts::PI;

    use super::*;

    const W: u32 = 64;

    fn canvas() -> Vec<u32> {
        vec![0; (W * W) as usize]
    }

    fn alpha(buf: &[u32], x: u32, y: u32) -> u32 {
        buf[(y * W + x) as usize] >> 24
    }

    fn paint(color: Color, style: PaintStyle, width: f32) -> Paint {
        Paint::new().color(color).style(style).stroke_width(width)
    }

    #[test]
    fn shadow_coverage_is_a_gaussian_edge() {
        assert!((shadow_coverage(0.0, 4.0) - 0.5).abs() < 1e-3);
        for d in [0.5, 2.0, 5.0, 9.0] {
            let sum = shadow_coverage(d, 4.0) + shadow_coverage(-d, 4.0);
            assert!((sum - 1.0).abs() < 1e-4, "{d}: {sum}");
        }
        assert!(shadow_coverage(12.0, 4.0) < 0.002);
        assert!(shadow_coverage(-12.0, 4.0) > 0.998);
    }

    #[test]
    fn a_shadow_ramps_without_steps() {
        let mut buf = canvas();
        shadow(
            Rect::new(20.0, 16.0, 24.0, 32.0),
            6.0,
            4.0,
            Color::rgb(0, 0, 0),
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            ClipBox::surface(W, W),
        );
        let row: Vec<u32> = (0..W).map(|x| alpha(&buf, x, 32)).collect();
        assert_eq!(row[2], 0, "{row:?}");
        assert!(row[32] > 250, "{row:?}");
        assert!(
            row[19].abs_diff(128) < 24 && row[20].abs_diff(128) < 24,
            "{row:?}"
        );
        for x in 1..32 {
            assert!(row[x] >= row[x - 1], "not rising at {x}: {row:?}");
            assert!(row[x] - row[x - 1] < 40, "hard step at {x}: {row:?}");
        }
    }

    #[test]
    fn a_fill_is_solid_inside_and_empty_past_its_corners() {
        let mut buf = canvas();
        let p = paint(Color::rgb(255, 255, 255), PaintStyle::Fill, 0.0);
        draw(
            Rect::new(8.0, 8.0, 40.0, 24.0),
            10.0,
            &p,
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            ClipBox::surface(W, W),
        );
        assert_eq!(alpha(&buf, 28, 20), 255, "middle");
        assert_eq!(alpha(&buf, 8, 20), 255, "left edge between the corners");
        assert_eq!(alpha(&buf, 8, 8), 0, "the corner is cut away");
        assert_eq!(alpha(&buf, 7, 20), 0, "outside");
        let arc = alpha(&buf, 8, 14);
        assert!(arc > 0 && arc < 255, "corner arc is antialiased, got {arc}");
    }

    #[test]
    fn coverage_adds_up_to_the_area() {
        let mut buf = canvas();
        let p = paint(Color::rgb(255, 255, 255), PaintStyle::Fill, 0.0);
        let (w, h, r) = (30.5_f32, 20.25_f32, 6.0_f32);
        draw(
            Rect::new(10.3, 12.6, w, h),
            r,
            &p,
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            ClipBox::surface(W, W),
        );
        let total: f32 = buf.iter().map(|px| (px >> 24) as f32 / 255.0).sum();
        let area = w * h - (4.0 - PI) * r * r;
        assert!((total - area).abs() < area * 0.01, "{total} vs {area}");
    }

    #[test]
    fn a_large_radius_makes_a_pill() {
        let mut buf = canvas();
        let p = paint(Color::rgb(255, 255, 255), PaintStyle::Fill, 0.0);
        draw(
            Rect::new(4.0, 4.0, 40.0, 16.0),
            100.0,
            &p,
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            ClipBox::surface(W, W),
        );
        assert!(
            alpha(&buf, 4, 12) > 240,
            "the round end reaches the left edge"
        );
        assert_eq!(alpha(&buf, 3, 12), 0);
        assert!(alpha(&buf, 5, 5) < 128, "and curves away above it");
        assert_eq!(alpha(&buf, 24, 4), 255, "flat top");
        assert_eq!(alpha(&buf, 4, 4), 0);
    }

    #[test]
    fn a_stroke_draws_the_outline_and_leaves_the_middle() {
        let mut buf = canvas();
        let p = paint(Color::rgb(255, 255, 255), PaintStyle::Stroke, 2.0);
        draw(
            Rect::new(10.0, 10.0, 40.0, 30.0),
            6.0,
            &p,
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            ClipBox::surface(W, W),
        );
        assert_eq!(alpha(&buf, 30, 25), 0, "middle stays empty");
        assert_eq!(alpha(&buf, 9, 25), 255);
        assert_eq!(alpha(&buf, 10, 25), 255);
        assert_eq!(alpha(&buf, 8, 25), 0);
        assert_eq!(alpha(&buf, 11, 25), 0);
    }

    #[test]
    fn a_hairline_fades_instead_of_vanishing() {
        let mut buf = canvas();
        let p = paint(Color::rgb(255, 255, 255), PaintStyle::Stroke, 0.5);
        draw(
            Rect::new(10.5, 10.5, 40.0, 30.0),
            0.0,
            &p,
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            ClipBox::surface(W, W),
        );
        let a = alpha(&buf, 10, 25);
        assert!(
            (120..=135).contains(&a),
            "half a pixel wide is half covered, got {a}"
        );
    }

    #[test]
    fn the_clip_is_kept() {
        let mut buf = canvas();
        let p = paint(Color::rgb(255, 255, 255), PaintStyle::Fill, 0.0);
        let clip = ClipBox::surface(W, W).intersect(Rect::new(0.0, 0.0, 20.0, 64.0));
        draw(
            Rect::new(8.0, 8.0, 40.0, 24.0),
            4.0,
            &p,
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            W,
            clip,
        );
        assert_eq!(alpha(&buf, 19, 20), 255);
        assert_eq!(alpha(&buf, 20, 20), 0);
    }
}
