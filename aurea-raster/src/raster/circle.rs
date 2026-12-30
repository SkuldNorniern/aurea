//! Circles: analytic coverage, row by row.

use crate::clip::ClipBox;
use crate::geometry::point::Point;
use crate::math::{ceil, floor, round, sqrt};
use crate::numeric::f32_to_i32_clamped;
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::Paint;
use crate::paint::PaintStyle;
use crate::raster::band::Band;
use crate::raster::blend::ConstSrc;
use crate::raster::pixel;
use alloc::vec::Vec;
use core::f32::consts::FRAC_1_SQRT_2;

/// How far from an edge, in pixels, a pixel centre can be and still be partly covered: half the
/// diagonal of a pixel.
const EDGE_REACH: f32 = FRAC_1_SQRT_2;

/// The circle edge as seen from one pixel centre, `(dx, dy)` from the circle's centre and `d`
/// away. Its unit normal is `(a, b) / d`, kept undivided so a pixel costs one division per edge.
#[derive(Clone, Copy)]
struct Normal {
    a: f32,
    b: f32,
    d: f32,
}

impl Normal {
    fn at(dx: f32, dy: f32, d: f32) -> Self {
        let (x, y) = (dx.abs(), dy.abs());
        if d < 1e-4 {
            return Self {
                a: 1.0,
                b: 0.0,
                d: 1.0,
            };
        }
        Self {
            a: x.max(y),
            b: x.min(y),
            d,
        }
    }
}

/// Area of a pixel on the inner side of a straight edge whose centre-to-edge distance is `t`
/// (positive when the centre is inside).
fn half_plane_area(t: f32, n: Normal) -> f32 {
    let Normal { a, b, d } = n;
    let u = t * d;
    let reach = (a + b) / 2.0;
    if u >= reach {
        return 1.0;
    }
    if u <= -reach {
        return 0.0;
    }
    if u.abs() <= (a - b) / 2.0 || b < 1e-6 * d {
        return (0.5 + u / a).clamp(0.0, 1.0);
    }
    // The edge cuts off a triangle at one corner.
    let q = reach - u.abs();
    let corner = q * q / (2.0 * a * b);
    if u > 0.0 { 1.0 - corner } else { corner }
}

/// Largest radius whose edge coverage is cached. Edge work grows with the radius while the fill
/// between the edges grows with its square, so a big circle gains little, and it rarely repeats.
const MAX_CACHED_RADIUS: f32 = 64.0;

/// Circle shapes kept per cache.
const CACHED_SHAPES: usize = 8;

/// Columns far enough out to never clip a cached row's spans.
const OPEN: i32 = 1 << 20;

/// One row of a cached circle: its spans as [`row_spans`] gives them, and where its edge
/// coverage starts in [`Shape::covs`] (the left edge, then the right).
#[derive(Clone, Copy, Debug)]
struct CachedRow {
    spans: [i32; 4],
    start: usize,
}

/// A circle's edge coverage, worked out once with the centre `(fx, fy)` inside pixel `(0, 0)`.
#[derive(Debug, Default)]
struct Shape {
    key: [u32; 3],
    first_row: i32,
    rows: Vec<CachedRow>,
    covs: Vec<f32>,
}

impl Shape {
    fn row(&self, y: i32) -> Option<&CachedRow> {
        self.rows
            .get(usize::try_from(y.checked_sub(self.first_row)?).ok()?)
    }

    fn build(&mut self, key: [u32; 3], center: Point, radius: f32) {
        self.key = key;
        self.rows.clear();
        self.covs.clear();
        self.first_row = f32_to_i32_clamped(floor(-radius - 1.0));
        let end = f32_to_i32_clamped(ceil(radius + 1.0)) + 1;
        for y in self.first_row..end {
            let start = self.covs.len();
            let spans = row_spans(center, radius, -OPEN, OPEN, y).unwrap_or([0; 4]);
            let [xo0, xi0, xi1, xo1] = spans;
            let edge = (xo0..xi0).chain(xi1..xo1);
            self.covs
                .extend(edge.map(|x| circle_coverage(center, radius, x as f32, y as f32)));
            self.rows.push(CachedRow { spans, start });
        }
    }
}

/// Remembers the edge coverage of recently drawn filled circles for [`draw_cached`]. Coverage
/// depends only on the radius and the centre's offset inside its pixel, not on the clip or the
/// whole-pixel position, so a repeated circle shape is a lookup.
#[derive(Debug, Default)]
pub struct EdgeCache {
    shapes: Vec<Shape>,
    next: usize,
}

impl EdgeCache {
    /// The cached shape for a circle and the whole-pixel position of its centre, or `None` when
    /// it is too big or too far out to cache.
    fn shape(&mut self, center: Point, radius: f32) -> Option<((i32, i32), &Shape)> {
        if !(radius > 0.0
            && radius <= MAX_CACHED_RADIUS
            && center.x.abs() < 1e6
            && center.y.abs() < 1e6)
        {
            return None;
        }
        let (fx_floor, fy_floor) = (floor(center.x), floor(center.y));
        let at = (f32_to_i32_clamped(fx_floor), f32_to_i32_clamped(fy_floor));
        let (fx, fy) = (center.x - fx_floor, center.y - fy_floor);
        let key = [radius.to_bits(), fx.to_bits(), fy.to_bits()];
        let found = self.shapes.iter().position(|s| s.key == key);
        let slot = found.unwrap_or_else(|| {
            let slot = if self.shapes.len() < CACHED_SHAPES {
                self.shapes.push(Shape::default());
                self.shapes.len() - 1
            } else {
                let slot = self.next;
                self.next = (slot + 1) % CACHED_SHAPES;
                slot
            };
            self.shapes[slot].build(key, Point::new(fx, fy), radius);
            slot
        });
        Some((at, &self.shapes[slot]))
    }
}

/// Padding, in pixels, on each outer-chord span edge so rounding never drops a pixel.
const STROKE_SPAN_PAD: i32 = 2;

/// Per-circle values shared by every row of a stroked circle.
struct CircleStrokeCtx<'a> {
    clip: ClipBox,
    center: Point,
    outer: f32,
    inner: f32,
    paint: &'a Paint,
    mode: BlendMode,
}

struct CircleFillCtx<'a> {
    clip: ClipBox,
    paint: &'a Paint,
    mode: BlendMode,
    c_full: u32,
    opaque_fast: bool,
    const_src: Option<ConstSrc>,
}

/// Fills or strokes a circle of `radius` around `center`, blended with `mode`, inside `clip`.
/// A stroke is centred on the circle's edge. Dashes, caps and joins are not drawn here: check
/// [`Paint::needs_path_stroke`](crate::paint::Paint::needs_path_stroke) first.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::Paint;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::circle;
///
/// let (w, h) = (6, 6);
/// let mut buf = vec![0u32; 36];
/// let paint = Paint::new().color(Color::rgb(0, 255, 0));
/// circle::draw(
///     Point::new(3.0, 3.0),
///     2.0,
///     &paint,
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     w,
///     ClipBox::surface(w, h),
/// );
/// assert_eq!(buf[3 * 6 + 3], 0xff00_ff00);
/// ```
pub fn draw(
    center: Point,
    radius: f32,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
) {
    draw_with(center, radius, paint, mode, buf, bw, clip, None);
}

/// [`draw`] that keeps the edge coverage of small filled circles in `cache`, so the same circle
/// shape drawn again, at any whole-pixel offset, skips the area math. Pixels are the same as
/// [`draw`] gives. Keep one cache per thread.
#[allow(clippy::too_many_arguments)]
pub fn draw_cached(
    center: Point,
    radius: f32,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    cache: &mut EdgeCache,
) {
    draw_with(center, radius, paint, mode, buf, bw, clip, Some(cache));
}

#[allow(clippy::too_many_arguments)]
fn draw_with(
    center: Point,
    radius: f32,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    cache: Option<&mut EdgeCache>,
) {
    let reach = match paint.style {
        PaintStyle::Fill => radius,
        PaintStyle::Stroke => radius + paint.stroke_width / 2.0,
    } + 1.0;
    let x0 = f32_to_u32_clamped(floor(center.x - reach).max(clip.left())).min(clip.x1);
    let y0 = f32_to_u32_clamped(floor(center.y - reach).max(clip.top())).min(clip.y1);
    let x1 = f32_to_u32_clamped(ceil(center.x + reach).max(clip.left())).min(clip.x1);
    let y1 = f32_to_u32_clamped(ceil(center.y + reach).max(clip.top())).min(clip.y1);

    match paint.style {
        PaintStyle::Fill => {
            fill_circle_region(
                center,
                radius,
                paint,
                mode,
                buf,
                bw,
                clip,
                [x0, y0, x1, y1],
                cache,
            );
        }
        PaintStyle::Stroke => {
            stroke_circle_region(center, radius, paint, mode, buf, bw, clip, x0, y0, x1, y1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_circle_region(
    center: Point,
    radius: f32,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    [x0, y0, x1, y1]: [u32; 4],
    cache: Option<&mut EdgeCache>,
) {
    let ctx = CircleFillCtx {
        clip,
        paint,
        mode,
        c_full: pixel::color_to_u32(paint.brush.color()),
        opaque_fast: mode == BlendMode::Normal && paint.brush.color().a == 255,
        const_src: (mode == BlendMode::Normal)
            .then(|| ConstSrc::new(pixel::color_to_u32(paint.brush.color()), buf.space())),
    };

    if let Some(cache) = cache
        && let Some((origin, entry)) = cache.shape(center, radius)
    {
        for y in y0..y1 {
            let Some(row) = entry.row(y as i32 - origin.1) else {
                continue;
            };
            let [uo0, ui0, ui1, uo1] = row.spans;
            let shift = origin.0;
            let xo0 = (uo0 + shift).max(x0 as i32).min(x1 as i32);
            let xo1 = (uo1 + shift).min(x1 as i32).max(x0 as i32);
            let xi0 = (ui0 + shift).clamp(xo0, xo1);
            let xi1 = (ui1 + shift).clamp(xo0, xo1);
            let left = row.start;
            let right = left + (ui0 - uo0).unsigned_abs() as usize;
            let spans = [xo0, xi0, xi1, xo1];
            fill_circle_row(buf, bw, &ctx, spans, y, |x, on_right| {
                if on_right {
                    entry.covs[right + (x - shift - ui1).unsigned_abs() as usize]
                } else {
                    entry.covs[left + (x - shift - uo0).unsigned_abs() as usize]
                }
            });
        }
        return;
    }

    for y in y0..y1 {
        let spans = row_spans(center, radius, x0 as i32, x1 as i32, y as i32);
        if let Some(spans) = spans {
            fill_circle_row(buf, bw, &ctx, spans, y, |x, _| {
                circle_coverage(center, radius, x as f32, y as f32)
            });
        }
    }
}

/// The pixel columns of row `y` as `[xo0, xi0, xi1, xo1]`: the circle's edge crosses `xo0..xi0`
/// and `xi1..xo1`, and `xi0..xi1` is inside. `None` for a row the circle misses. Columns are
/// kept inside `x0..x1`.
fn row_spans(center: Point, radius: f32, x0: i32, x1: i32, y: i32) -> Option<[i32; 4]> {
    // The row's top and bottom edges, from the circle's centre. The circle's edge crosses the
    // row between the chords there: outside the wider one nothing is covered, inside the
    // narrower one everything is, and only the pixels between need their area worked out.
    let (top, bottom) = (y as f32 - center.y, y as f32 + 1.0 - center.y);
    let near = if top <= 0.0 && bottom >= 0.0 {
        0.0
    } else {
        top.abs().min(bottom.abs())
    };
    let far = top.abs().max(bottom.abs());
    if near >= radius {
        return None;
    }
    let chord = |dy: f32| sqrt((radius * radius - dy * dy).max(0.0));
    let half_out = if near == 0.0 { radius } else { chord(near) };
    let xo0 = f32_to_i32_clamped(floor(center.x - half_out).max(x0 as f32)).min(x1);
    let xo1 = f32_to_i32_clamped(ceil(center.x + half_out).min(x1 as f32)).max(x0);

    let (xi0, xi1) = if far < radius {
        let half_in = chord(far);
        let a = f32_to_i32_clamped(ceil(center.x - half_in));
        let b = f32_to_i32_clamped(floor(center.x + half_in));
        if a < b {
            (a.clamp(xo0, xo1), b.clamp(xo0, xo1))
        } else {
            (xo0, xo0)
        }
    } else {
        (xo0, xo0)
    };
    Some([xo0, xi0, xi1, xo1])
}

fn fill_circle_row(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &CircleFillCtx,
    [xo0, xi0, xi1, xo1]: [i32; 4],
    y: u32,
    cov_at: impl Fn(i32, bool) -> f32,
) {
    fill_circle_edge_span(buf, bw, ctx, xo0, xi0, y, |x| cov_at(x, false));

    if xi0 < xi1 {
        let row_start = y as usize * bw as usize;
        let span = row_start + xi0.unsigned_abs() as usize..row_start + xi1.unsigned_abs() as usize;
        // a clip may reach past the buffer's rows: those spans are skipped
        if ctx.opaque_fast {
            if let Some(pixels) = buf.get_mut(span) {
                pixels.fill(ctx.c_full);
            }
        } else if let (Some(src), Some(pixels)) = (ctx.const_src, buf.get_mut(span)) {
            src.over_span(pixels);
        } else {
            for x in xi0..xi1 {
                pixel::put(buf, bw, ctx.clip, x, y as i32, ctx.c_full, ctx.mode);
            }
        }
    }

    fill_circle_edge_span(buf, bw, ctx, xi1, xo1, y, |x| cov_at(x, true));
}

fn fill_circle_edge_span(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &CircleFillCtx,
    xa: i32,
    xb: i32,
    y: u32,
    cov_at: impl Fn(i32) -> f32,
) {
    for x in xa..xb {
        let cov = cov_at(x);
        if cov <= 0.0 {
            continue;
        }
        match ctx.const_src {
            Some(src) if ctx.clip.contains(x, y as i32) => {
                let alpha = f32_to_u32_clamped(round(f32::from(ctx.paint.brush.color().a) * cov));
                if let Some(p) = buf.get_mut((y * bw) as usize + x.unsigned_abs() as usize) {
                    *p = src.over_at_alpha(*p, alpha);
                }
            }
            Some(_) => {}
            None => {
                let c = pixel::color_to_u32_with_coverage(ctx.paint.brush.color(), cov);
                pixel::put(buf, bw, ctx.clip, x, y as i32, c, ctx.mode);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_circle_region(
    center: Point,
    radius: f32,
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
    let ctx = CircleStrokeCtx {
        clip,
        center,
        outer: radius + half,
        inner: radius - half,
        paint,
        mode,
    };
    for y in y0..y1 {
        stroke_circle_row(buf, bw, &ctx, x0, x1, y);
    }
}

/// Splits a row into the spans that can hold stroke pixels: the outer chord, minus the
/// inner chord when it is wide enough to skip. Pixels outside those spans have no coverage,
/// so they are never tested.
fn stroke_circle_row(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &CircleStrokeCtx<'_>,
    x0: u32,
    x1: u32,
    y: u32,
) {
    let dy = y as f32 + 0.5 - ctx.center.y;
    let chord = |r: f32| sqrt((r * r - dy * dy).max(0.0));
    let half_out = chord(ctx.outer + EDGE_REACH);
    let pad = STROKE_SPAN_PAD;
    let lo = (f32_to_i32_clamped(floor(ctx.center.x - half_out)) - pad).max(x0 as i32);
    let hi = (f32_to_i32_clamped(ceil(ctx.center.x + half_out)) + pad).min(x1 as i32);
    if lo >= hi {
        return;
    }
    // a stroke wider than the circle has no hole (and a negative radius must not square up)
    let hole = ctx.inner - EDGE_REACH;
    let half_in = if hole > 0.0 { chord(hole) } else { 0.0 };
    if half_in < 1.0 {
        stroke_circle_span(buf, bw, ctx, y, lo, hi);
        return;
    }
    // Centres in [skip_lo, skip_hi) lie at least a pixel inside the hole.
    let skip_lo = f32_to_i32_clamped(ceil(ctx.center.x - half_in + 0.5));
    let skip_hi = f32_to_i32_clamped(floor(ctx.center.x + half_in - 1.5)) + 1;
    stroke_circle_span(buf, bw, ctx, y, lo, skip_lo.min(hi));
    stroke_circle_span(buf, bw, ctx, y, skip_hi.max(lo), hi);
}

fn stroke_circle_span(
    buf: &mut Band<'_>,
    bw: u32,
    ctx: &CircleStrokeCtx<'_>,
    y: u32,
    xa: i32,
    xb: i32,
) {
    let dy = y as f32 + 0.5 - ctx.center.y;
    // an edge on a circle this small is counted out, which also gives a hole of no size no edge
    let outer_small = ctx.outer < SMALL_RADIUS;
    let inner_small = ctx.inner < SMALL_RADIUS;
    for x in xa..xb {
        let dx = x as f32 + 0.5 - ctx.center.x;
        let d = sqrt(dx * dx + dy * dy);
        let n = Normal::at(dx, dy, d);
        let cov = if outer_small || inner_small {
            let outer = if outer_small {
                sampled_area(ctx.outer, dx, dy, d)
            } else {
                half_plane_area(ctx.outer - d, n)
            };
            let inner = if inner_small {
                sampled_area(ctx.inner, dx, dy, d)
            } else {
                half_plane_area(ctx.inner - d, n)
            };
            (outer - inner).max(0.0)
        } else {
            (half_plane_area(ctx.outer - d, n) - half_plane_area(ctx.inner - d, n)).max(0.0)
        };
        if cov > 0.0 {
            let c = pixel::color_to_u32_with_coverage(ctx.paint.brush.color(), cov);
            pixel::put(buf, bw, ctx.clip, x, y as i32, c, ctx.mode);
        }
    }
}

fn circle_coverage(center: Point, radius: f32, px: f32, py: f32) -> f32 {
    let cx = px + 0.5;
    let cy = py + 0.5;
    let (dx, dy) = (cx - center.x, cy - center.y);
    let d = sqrt(dx * dx + dy * dy);
    if radius < SMALL_RADIUS {
        return sampled_area(radius, dx, dy, d);
    }
    if d >= radius + EDGE_REACH {
        return 0.0;
    }
    if d <= radius - EDGE_REACH {
        return 1.0;
    }
    half_plane_area(radius - d, Normal::at(dx, dy, d))
}

/// Circles under this radius bend too much across a pixel to read as a straight edge.
const SMALL_RADIUS: f32 = 3.0;

/// Rows each pixel of a small circle is cut into; each row's covered length is exact.
const ROWS: u16 = 16;

/// Area of the pixel centred `(dx, dy)` from a disc's centre, `d` away, that a disc of `radius`
/// covers: [`ROWS`] strips across the pixel, each as long as the disc's chord there.
fn sampled_area(radius: f32, dx: f32, dy: f32, d: f32) -> f32 {
    if radius <= 0.0 || d >= radius + EDGE_REACH {
        return 0.0;
    }
    if d <= radius - EDGE_REACH {
        return 1.0;
    }
    let r2 = radius * radius;
    let rows = f32::from(ROWS);
    let (left, right) = (dx - 0.5, dx + 0.5);
    let mut covered = 0.0;
    for j in 0..ROWS {
        let y = dy - 0.5 + (f32::from(j) + 0.5) / rows;
        let half = sqrt((r2 - y * y).max(0.0));
        covered += (right.min(half) - left.max(-half)).max(0.0);
    }
    covered / rows
}

#[cfg(test)]
mod tests {
    use crate::clip::ClipBox;
    use crate::geometry::point::Point;
    use crate::math::sqrt;
    use crate::paint::BlendMode;
    use crate::paint::Paint;
    use crate::paint::PaintStyle;
    use crate::paint::color::Color;
    use crate::raster::band::Band;
    use alloc::vec;

    const SIDE: u32 = 128;

    /// The largest difference from the ring `inner..=outer`, with a 16 by 16 sample grid per pixel.
    fn worst_from_truth(radius: f32, paint: &Paint, inner: f32, outer: f32) -> f32 {
        let center = Point::new(64.25, 63.5);
        let mut px = vec![0_u32; (SIDE * SIDE) as usize];
        super::draw(
            center,
            radius,
            paint,
            BlendMode::Normal,
            &mut Band::whole(&mut px),
            SIDE,
            ClipBox::surface(SIDE, SIDE),
        );
        let mut worst = 0.0_f32;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let mut inside = 0.0;
                for (sx, sy) in (0..16).flat_map(|sy| (0..16).map(move |sx| (sx, sy))) {
                    let dx = x as f32 + (sx as f32 + 0.5) / 16.0 - center.x;
                    let dy = y as f32 + (sy as f32 + 0.5) / 16.0 - center.y;
                    let d = sqrt(dx * dx + dy * dy);
                    if d >= inner && d <= outer {
                        inside += 255.0 / 256.0;
                    }
                }
                let drawn = (px[(y * SIDE + x) as usize] >> 24) as f32;
                worst = worst.max((drawn - inside).abs());
            }
        }
        worst
    }

    #[test]
    fn a_cached_circle_draws_what_an_uncached_one_does() {
        const W: u32 = 80;
        let paint = Paint::new().color(Color::rgba(255, 255, 255, 200));
        let mut cache = super::EdgeCache::default();
        // shapes repeat at other whole-pixel offsets, some cut by the buffer's edges
        for i in 0..120_u32 {
            let frac = |k: u32| ((i % 12 * k) % 100) as f32 / 100.0;
            let radius = 2.0 + frac(13) * 14.0;
            let center = Point::new(i as f32 % 7.0 * 10.0 - 4.0 + frac(37), 17.0 + frac(53));
            let mut plain = vec![0_u32; (W * W) as usize];
            let mut cached = plain.clone();
            let clip = ClipBox::surface(W, W);
            let args = (&paint, BlendMode::Normal);
            super::draw(
                center,
                radius,
                args.0,
                args.1,
                &mut Band::whole(&mut plain),
                W,
                clip,
            );
            let band = &mut Band::whole(&mut cached);
            super::draw_cached(center, radius, args.0, args.1, band, W, clip, &mut cache);
            assert!(plain == cached, "{radius} at {center:?}");
        }
    }

    #[test]
    fn a_circle_stays_near_its_true_coverage() {
        let white = Paint::new().color(Color::rgb(255, 255, 255));
        for radius in [0.6, 1.5, 2.5, 3.0, 5.0, 11.5, 40.0] {
            let worst = worst_from_truth(radius, &white, 0.0, radius);
            assert!(worst <= 32.0, "filled, {radius}: {worst}");
            // the widest is a stroke that leaves no hole
            for width in [1.0, 1.5, 3.0, 12.0] {
                let line = white.clone().style(PaintStyle::Stroke).stroke_width(width);
                let half = width / 2.0;
                let worst = worst_from_truth(radius, &line, radius - half, radius + half);
                assert!(worst <= 32.0, "{radius}, {width}: {worst}");
            }
        }
    }
}
