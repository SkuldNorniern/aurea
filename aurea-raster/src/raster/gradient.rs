//! Gradients in pixels: a colour table, and where on it each pixel is.

use crate::clip::ClipBox;
use crate::geometry::path::Path;
use crate::geometry::point::Point;
use crate::geometry::rect::Rect;
use crate::geometry::transform::Transform;
use crate::math::{cos, hypot, round, sin, sqrt};
use crate::numeric::{f32_to_u8_clamped, f32_to_u32_clamped};
use crate::paint::BlendMode;
use crate::paint::brush::Brush;
use crate::paint::color::Color;
use crate::paint::gradient::{
    ConicGradient, GradientSpread, GradientStop, LinearGradient, RadialGradient,
};
use crate::raster::band::Band;
use crate::raster::blend::{BlendSpace, ConstSrc, LinearLuts, blend_pixel};
use crate::raster::fill::{PathScratch, cover_path};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::f32::consts::TAU;
use core::hash::{Hash, Hasher};
use core::mem;
use core::slice::from_mut;

/// Steps in the table of two stops at the ends. No channel has more.
const PLAIN: usize = 256;
/// Steps in any other table, where a part of it can run through all of a channel.
const FINE: usize = 1024;
/// The place of a pixel the gradient does not reach.
const NOWHERE: u16 = u16::MAX;

/// A gradient's colours from offset 0 to 1. Shared by every draw with the same stops.
#[derive(Debug)]
pub struct GradientTable {
    argb: Vec<u32>,
    rgba: Arc<[u8]>,
    hash: u64,
    opaque: bool,
}

/// Hashes what a [`GradientTable`] of `brush` is made from.
pub fn hash_stops(brush: &Brush, hasher: &mut impl Hasher) {
    if let Some(ramp) = brush.ramp() {
        ramp.premultiplied.hash(hasher);
        for stop in ramp.stops() {
            stop.offset.to_bits().hash(hasher);
            stop.color.hash(hasher);
        }
    }
}

impl GradientTable {
    /// The colours of `brush`, which [`hash_stops`] hashed to `hash`. `None` for one with no stops.
    pub fn new(brush: &Brush, hash: u64) -> Option<Self> {
        let ramp = brush.ramp()?;
        let stops = ramp.stops();
        let argb = colors(stops, ramp.premultiplied)?;
        let rgba = argb
            .iter()
            .flat_map(|c| {
                let [a, r, g, b] = c.to_be_bytes();
                [r, g, b, a]
            })
            .collect();
        Some(Self {
            opaque: stops.iter().all(|stop| stop.color.a == 255),
            argb,
            rgba,
            hash,
        })
    }

    /// The colours as straight RGBA bytes.
    pub fn rgba(&self) -> &Arc<[u8]> {
        &self.rgba
    }

    /// The hash it was made with.
    pub fn hash(&self) -> u64 {
        self.hash
    }

    /// How many colours it has.
    pub fn len(&self) -> usize {
        self.argb.len()
    }

    /// Never: a table has colours.
    pub fn is_empty(&self) -> bool {
        self.argb.is_empty()
    }
}

/// The table over `stops`, their offsets held to 0 to 1 and in order.
fn colors(stops: &[GradientStop], premultiplied: bool) -> Option<Vec<u32>> {
    let last = stops.last()?;
    let ends =
        stops.len() == 1 || (stops.len() == 2 && stops[0].offset <= 0.0 && last.offset >= 1.0);
    let steps = if ends { PLAIN } else { FINE };
    let mut out = Vec::with_capacity(steps);
    let mut next = 0;
    let (mut from, mut to) = (0.0_f32, 0.0_f32);
    let place = |stop: Option<&GradientStop>, before: f32| {
        stop.map_or(f32::INFINITY, |stop| {
            stop.offset.clamp(0.0, 1.0).max(before)
        })
    };
    to = place(stops.first(), to);
    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        while t >= to && next < stops.len() {
            next += 1;
            from = to;
            to = place(stops.get(next), from);
        }
        out.push(match (next.checked_sub(1), stops.get(next)) {
            (Some(before), Some(after)) => mix(
                stops[before].color,
                after.color,
                (t - from) / (to - from),
                premultiplied,
            ),
            (None, Some(only)) => pack(only.color),
            (_, None) => pack(last.color),
        });
    }
    Some(out)
}

fn pack(c: Color) -> u32 {
    u32::from_be_bytes([c.a, c.r, c.g, c.b])
}

fn mix(a: Color, b: Color, t: f32, premultiplied: bool) -> u32 {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let alpha = lerp(f32::from(a.a), f32::from(b.a));
    let channel = |x: u8, y: u8| {
        let (x, y) = (f32::from(x), f32::from(y));
        f32_to_u8_clamped(round(if premultiplied && alpha > 0.0 {
            lerp(x * f32::from(a.a), y * f32::from(b.a)) / alpha
        } else {
            lerp(x, y)
        }))
    };
    let rgb = [channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b)];
    u32::from_be_bytes([f32_to_u8_clamped(round(alpha)), rgb[0], rgb[1], rgb[2]])
}

/// How a [`Shade`] finds a pixel's offset from its place `q` on the gradient's own axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShadeKind {
    /// `q.x`.
    Linear,
    /// `length(q) * args[0] + args[1]`.
    Radial,
    /// Two circles: the larger `t` with `q` on the circle around `t * args[0..2]` of radius
    /// `args[2] + t * args[3]`.
    Cone,
    /// The turn of `q` from the x axis times `args[0]`.
    Conic,
}

/// A gradient laid on pixels. The offset at a pixel is a function of its centre alone, so tiles and
/// partial frames meet.
#[derive(Debug, Clone)]
pub struct Shade {
    /// Pixel to gradient axes: `q.x = m[0] * x + m[1] * y + m[2]`, then `q.y` from the other
    /// three.
    pub map: [f32; 6],
    /// What `kind` reads.
    pub args: [f32; 4],
    /// The colours.
    pub table: Arc<GradientTable>,
    /// How the offset is found.
    pub kind: ShadeKind,
    /// What is before offset 0 and past offset 1.
    pub spread: GradientSpread,
}

/// `x' = m[0] * x + m[1] * y + m[2]`, `y' = m[3] * x + m[4] * y + m[5]`.
type Affine = [f64; 6];

/// `first`, then `then`.
fn compose(first: Affine, then: Affine) -> Affine {
    let row = |a: f64, b: f64, c: f64| {
        [
            a * first[0] + b * first[3],
            a * first[1] + b * first[4],
            a * first[2] + b * first[5] + c,
        ]
    };
    let [a, b, c] = row(then[0], then[1], then[2]);
    let [d, e, f] = row(then[3], then[4], then[5]);
    [a, b, c, d, e, f]
}

/// The way back through `t`. `None` when it flattens the plane or is not finite.
fn inverse(t: Transform) -> Option<Affine> {
    let [a, b, c, d, e, f] = [t.m11, t.m21, t.m31, t.m12, t.m22, t.m32].map(f64::from);
    let det = a * e - b * d;
    let area = (a * a + d * d) * (b * b + e * e);
    if !(det * det > 1e-12 * area && area.is_finite()) {
        return None;
    }
    Some([
        e / det,
        -b / det,
        (b * f - c * e) / det,
        -d / det,
        a / det,
        (c * d - a * f) / det,
    ])
}

/// Moves `origin` to 0 and divides by `unit`.
fn around(origin: Point, unit: f64) -> Affine {
    let (x, y) = (f64::from(origin.x), f64::from(origin.y));
    [1.0 / unit, 0.0, -x / unit, 0.0, 1.0 / unit, -y / unit]
}

#[allow(clippy::cast_possible_truncation)] // a pixel's place needs no more digits
fn narrow(map: Affine) -> [f32; 6] {
    map.map(|v| v as f32)
}

impl Shade {
    /// `brush` on pixels, `to_pixels` taking its coordinates there. `None` when it paints nothing:
    /// a solid colour, a line, circle or turn of no size, or a transform that flattens it.
    pub fn new(brush: &Brush, to_pixels: Transform, table: Arc<GradientTable>) -> Option<Self> {
        let ramp = brush.ramp()?;
        let back = inverse(ramp.transform.multiply(to_pixels))?;
        let (kind, own, args) = match brush {
            Brush::Solid(_) => return None,
            Brush::Linear(gradient) => linear(gradient)?,
            Brush::Radial(gradient) => radial(gradient)?,
            Brush::Conic(gradient) => conic(gradient)?,
        };
        let mut map = narrow(compose(back, own));
        if kind == ShadeKind::Linear && ramp.spread == GradientSpread::Pad {
            inset(&mut map);
        }
        map.iter()
            .chain(&args)
            .all(|v| v.is_finite())
            .then_some(Self {
                map,
                args,
                table,
                kind,
                spread: ramp.spread,
            })
    }

    /// Whether every pixel it paints is opaque.
    pub fn is_opaque(&self) -> bool {
        self.table.opaque && self.kind != ShadeKind::Cone
    }

    /// Hashes everything it paints from.
    pub fn hash_into(&self, hasher: &mut impl Hasher) {
        (self.kind, self.spread, self.table.hash).hash(hasher);
        for v in self.map.iter().chain(&self.args) {
            v.to_bits().hash(hasher);
        }
    }

    /// Whether every pixel of a row has one place.
    fn is_level(&self) -> bool {
        self.kind == ShadeKind::Linear && self.map[0] == 0.0
    }

    /// Whether every row has the same places.
    fn is_upright(&self) -> bool {
        self.kind == ShadeKind::Linear && self.map[1] == 0.0
    }

    /// The places on the table of the pixels from `x` on in row `y`.
    fn places(&self, x: u32, y: u32, out: &mut [u16]) {
        let mut offsets = [0.0_f32; 64];
        let mut from = x;
        for out in out.chunks_mut(offsets.len()) {
            let offsets = &mut offsets[..out.len()];
            self.offsets(from, y, offsets);
            match self.spread {
                GradientSpread::Pad => {}
                GradientSpread::Repeat => {
                    for t in &mut *offsets {
                        *t -= whole(*t);
                    }
                }
                GradientSpread::Reflect => {
                    for t in &mut *offsets {
                        let half = *t * 0.5;
                        *t = 1.0 - (2.0 * (half - whole(half)) - 1.0).abs();
                    }
                }
            }
            let last = (self.table.len() - 1) as f32;
            for (out, t) in out.iter_mut().zip(&*offsets) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to 1023
                let place = (t.clamp(0.0, 1.0) * last + 0.5) as i32 as u16;
                *out = if t.is_nan() { NOWHERE } else { place };
            }
            #[allow(clippy::cast_possible_truncation)] // 64 at most
            let done = out.len() as u32;
            from += done;
        }
    }

    /// The offsets of the pixels from `x` on in row `y`, before the spread. NaN where it does not
    /// reach.
    fn offsets(&self, x: u32, y: u32, out: &mut [f32]) {
        let y = y as f32 + 0.5;
        let [a, b, c, d, e, f] = self.map;
        let (qx, qy) = (b * y + c, e * y + f);
        #[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)] // inside a frame
        let along = |i: usize| (x as i32 + i as i32) as f32 + 0.5;
        let args = self.args;
        match self.kind {
            ShadeKind::Linear => {
                for (i, t) in out.iter_mut().enumerate() {
                    *t = a * along(i) + qx;
                }
            }
            ShadeKind::Radial => {
                for (i, t) in out.iter_mut().enumerate() {
                    let (qx, qy) = (a * along(i) + qx, d * along(i) + qy);
                    *t = sqrt(qx * qx + qy * qy) * args[0] + args[1];
                }
            }
            ShadeKind::Conic => {
                for (i, t) in out.iter_mut().enumerate() {
                    *t = turn(a * along(i) + qx, d * along(i) + qy) * args[0];
                }
            }
            ShadeKind::Cone => {
                for (i, t) in out.iter_mut().enumerate() {
                    *t = on_cone(a * along(i) + qx, d * along(i) + qy, args);
                }
            }
        }
    }
}

/// `t` down to a whole number. Past what an `i32` holds, where nothing is left after the point,
/// anything.
fn whole(t: f32) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    let cut = t as i32 as f32;
    cut - f32::from(u8::from(cut > t))
}

/// The angle of `(x, y)` from the x axis on, 0 to 1 for a turn. Within 1e-6.
fn turn(x: f32, y: f32) -> f32 {
    let (long, short) = (x.abs().max(y.abs()), x.abs().min(y.abs()));
    let a = if long > 0.0 { short / long } else { 0.0 };
    let s = a * a;
    // atan over a turn, fitted on 0 to 1 for the least worst error
    let mut eighth = -0.001_865_155;
    for factor in [
        0.008_379_077,
        -0.018_529_844,
        0.030_802_906,
        -0.052_938_566,
        0.159_151_32,
    ] {
        eighth = eighth * s + factor;
    }
    eighth *= a;
    let quarter = if y.abs() > x.abs() {
        0.25 - eighth
    } else {
        eighth
    };
    let half = if x < 0.0 { 0.5 - quarter } else { quarter };
    if y < 0.0 { 1.0 - half } else { half }
}

/// Moves the ends of a line half a pixel in, so the end pixels take the end colours. One of a pixel
/// or less stays.
fn inset(map: &mut [f32; 6]) {
    let half = 0.5 * hypot(map[0], map[1]);
    if half < 0.5 {
        let longer = 1.0 / (1.0 - 2.0 * half);
        map[0] *= longer;
        map[1] *= longer;
        map[2] = (map[2] - half) * longer;
    }
}

type Laid = (ShadeKind, Affine, [f32; 4]);

fn linear(gradient: &LinearGradient) -> Option<Laid> {
    let (from, to) = (gradient.start, gradient.end);
    let (dx, dy) = (f64::from(to.x - from.x), f64::from(to.y - from.y));
    let square = dx * dx + dy * dy;
    if !(square > 0.0 && square.is_finite()) {
        return None;
    }
    let (x, y) = (dx / square, dy / square);
    let start = f64::from(from.x) * x + f64::from(from.y) * y;
    Some((ShadeKind::Linear, [x, y, -start, 0.0, 0.0, 0.0], [0.0; 4]))
}

fn radial(gradient: &RadialGradient) -> Option<Laid> {
    let (center, radius) = (gradient.center, gradient.radius);
    let (from, inner) = gradient.start.unwrap_or((center, 0.0));
    if !(radius >= 0.0 && inner >= 0.0) {
        return None;
    }
    // in units of the larger circle, around the first one
    let unit = radius.max(inner);
    let (dx, dy) = ((center.x - from.x) / unit, (center.y - from.y) / unit);
    let (first, grows) = (inner / unit, (radius - inner) / unit);
    let own = around(from, f64::from(unit));
    if dx == 0.0 && dy == 0.0 {
        return (grows != 0.0).then_some((
            ShadeKind::Radial,
            own,
            [1.0 / grows, -first / grows, 0.0, 0.0],
        ));
    }
    Some((ShadeKind::Cone, own, [dx, dy, first, grows]))
}

fn conic(gradient: &ConicGradient) -> Option<Laid> {
    let sweep = gradient.sweep;
    if sweep == 0.0 {
        return None;
    }
    let (sin, cos) = (
        f64::from(sin(gradient.angle)),
        f64::from(cos(gradient.angle)),
    );
    let way = f64::from(sweep.signum());
    let turned = [cos, sin, 0.0, -sin * way, cos * way, 0.0];
    let own = compose(around(gradient.center, 1.0), turned);
    Some((ShadeKind::Conic, own, [TAU / sweep.abs(), 0.0, 0.0, 0.0]))
}

/// The larger `t` whose circle of a [`ShadeKind::Cone`] goes through `(x, y)`, NaN for none.
fn on_cone(x: f32, y: f32, [dx, dy, first, grows]: [f32; 4]) -> f32 {
    let a = dx * dx + dy * dy - grows * grows;
    let b = x * dx + y * dy + first * grows;
    let c = x * x + y * y - first * first;
    let under = b * b - a * c;
    // a times t^2, less 2b times t, plus c, with no small difference of large numbers
    let sum = b + sqrt(under.max(0.0)).copysign(b);
    let one = if sum == 0.0 { 0.0 } else { c / sum };
    let other = if a.abs() > 1e-6 { sum / a } else { one };
    let (low, high) = (one.min(other), one.max(other));
    let on = |t: f32| under >= 0.0 && first + grows * t >= 0.0;
    let last = if on(low) { low } else { f32::NAN };
    if on(high) { high } else { last }
}

/// How a shade goes onto pixels.
#[derive(Debug, Clone, Copy)]
pub struct Over {
    /// Fades the shade, `0.0` to `1.0`.
    pub alpha: f32,
    /// How it blends.
    pub mode: BlendMode,
}

/// A shade's colours on their way onto pixels of one blend space.
struct Ink<'a> {
    table: &'a GradientTable,
    over: Over,
    space: BlendSpace,
    luts: LinearLuts,
}

impl Ink<'_> {
    #[inline]
    fn alpha_of(color: u32, coverage: f32) -> u32 {
        let alpha = color >> 24;
        if coverage >= 1.0 {
            return alpha;
        }
        f32_to_u32_clamped(round(alpha as f32 * coverage))
    }

    /// `color` at `alpha` over one pixel, as [`ConstSrc`] does it.
    #[inline]
    fn over_one(&self, color: u32, alpha: u32, px: u32) -> u32 {
        let [_, r, g, b] = color.to_be_bytes();
        let [under, dr, dg, db] = px.to_be_bytes();
        match u8::try_from(alpha) {
            Ok(alpha) if under == 255 && self.space == BlendSpace::Linear => {
                let mix = |c: u8, d: u8| self.luts.mix(self.luts.linear(c), d, alpha);
                0xFF00_0000 | (mix(r, dr) << 16) | (mix(g, dg) << 8) | mix(b, db)
            }
            _ => ConstSrc::new(color, self.space).over_at_alpha(px, alpha),
        }
    }

    /// Paints a run of pixels of one place and coverage.
    #[inline]
    fn run(&self, place: u16, coverage: f32, pixels: &mut [u32]) {
        let Some(&color) = self.table.argb.get(usize::from(place)) else {
            return;
        };
        let alpha = Self::alpha_of(color, coverage);
        if self.over.mode != BlendMode::Normal {
            let color = (alpha << 24) | (color & 0x00FF_FFFF);
            for px in pixels {
                *px = blend_pixel(color, *px, self.over.mode, self.space);
            }
        } else if alpha == 255 {
            pixels.fill(color);
        } else if alpha > 0 {
            ConstSrc::new(color, self.space).over_span_at_alpha(pixels, alpha);
        }
    }

    /// Paints a row of pixels, all covered.
    fn row(&self, places: &[u16], pixels: &mut [u32]) {
        let argb = &self.table.argb;
        let pixels = pixels.iter_mut().zip(places);
        if self.over.mode != BlendMode::Normal {
            for (px, &place) in pixels {
                self.run(place, self.over.alpha, from_mut(px));
            }
        } else if self.table.opaque && self.over.alpha >= 1.0 {
            for (px, &place) in pixels {
                if let Some(&color) = argb.get(usize::from(place)) {
                    *px = color;
                }
            }
        } else {
            let mut last = (NOWHERE, 0);
            let mut out = 0;
            for (px, &place) in pixels {
                if last != (place, *px) {
                    last = (place, *px);
                    out = argb.get(usize::from(place)).map_or(*px, |&color| {
                        self.over_one(color, Self::alpha_of(color, self.over.alpha), *px)
                    });
                }
                *px = out;
            }
        }
    }

    /// Paints a row of pixels, each covered as `coverage` says.
    fn covered_row(&self, places: &[u16], coverage: &[f32], pixels: &mut [u32]) {
        let mut from = 0;
        while let (Some(&place), Some(&covered)) = (places.get(from), coverage.get(from)) {
            let alike = places[from..]
                .iter()
                .zip(&coverage[from..])
                .take_while(|(p, c)| **p == place && **c == covered)
                .count();
            let run = &mut pixels[from..from + alike];
            self.run(place, covered * self.over.alpha, run);
            from += alike;
        }
    }
}

/// Fills `rect`, its edges snapped to the nearest pixel, with `shade` inside `clip`. `places` is
/// work space, reused from one call to the next.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::{point::Point, rect::Rect, transform::Transform};
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::brush::Brush;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::paint::gradient::LinearGradient;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::gradient::{GradientTable, Over, Shade, fill_rect};
/// use std::sync::Arc;
///
/// let brush = Brush::from(
///     LinearGradient::new(Point::new(0.0, 0.0), Point::new(4.0, 0.0))
///         .stop(0.0, Color::rgb(0, 0, 0))
///         .stop(1.0, Color::rgb(255, 255, 255)),
/// );
/// let table = Arc::new(GradientTable::new(&brush, 0).expect("two stops"));
/// let shade = Shade::new(&brush, Transform::identity(), table).expect("a line");
/// let mut buf = vec![0u32; 4];
/// fill_rect(
///     &shade,
///     Rect::new(0.0, 0.0, 4.0, 1.0),
///     Over { alpha: 1.0, mode: BlendMode::Normal },
///     &mut Band::whole(&mut buf),
///     4,
///     ClipBox::surface(4, 1),
///     &mut Vec::new(),
/// );
/// assert_eq!((buf[0], buf[3]), (0xff00_0000, 0xffff_ffff));
/// ```
pub fn fill_rect(
    shade: &Shade,
    rect: Rect,
    over: Over,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    places: &mut Vec<u16>,
) {
    let ClipBox { x0, y0, x1, y1 } = clip.intersect(rect);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let ink = Ink {
        table: &shade.table,
        over,
        space: buf.space(),
        luts: LinearLuts::get(buf.space()),
    };
    let wide = if shade.is_level() { 1 } else { x1 - x0 };
    places.clear();
    places.resize(wide as usize, NOWHERE);
    for y in y0..y1 {
        if y == y0 || !shade.is_upright() {
            shade.places(x0, y, places);
        }
        let row = (y * bw) as usize;
        let pixels = &mut buf[row + x0 as usize..row + x1 as usize];
        if shade.is_level() {
            ink.run(places[0], over.alpha, pixels);
        } else {
            ink.row(places, pixels);
        }
    }
}

/// Fills `path` with `shade` inside `clip`, its edges as [`fill_path`](super::fill::fill_path)
/// draws them.
pub fn fill_path(
    shade: &Shade,
    path: &Path,
    over: Over,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    scratch: &mut PathScratch,
) {
    let clip = ClipBox {
        x1: clip.x1.min(bw),
        ..clip
    };
    let ink = Ink {
        table: &shade.table,
        over,
        space: buf.space(),
        luts: LinearLuts::get(buf.space()),
    };
    let mut places = mem::take(&mut scratch.places);
    let mut rows = cover_path(path, clip, scratch);
    while let Some(row) = rows.next_row() {
        places.clear();
        places.resize(row.coverage.len(), NOWHERE);
        shade.places(row.x, row.y, &mut places);
        let from = (row.y * bw + row.x) as usize;
        ink.covered_row(&places, row.coverage, &mut buf[from..from + places.len()]);
    }
    scratch.places = places;
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const SIDE: u32 = 64;

    fn two(alpha: u8) -> [GradientStop; 2] {
        [
            GradientStop::new(0.0, Color::rgba(250, 10, 0, alpha)),
            GradientStop::new(1.0, Color::rgba(0, 10, 250, alpha)),
        ]
    }

    fn shade(brush: impl Into<Brush>) -> Option<Shade> {
        let brush = brush.into();
        let table = Arc::new(GradientTable::new(&brush, 0)?);
        Shade::new(&brush, Transform::identity(), table)
    }

    /// `brush` over a dark frame.
    fn painted(brush: impl Into<Brush>) -> Vec<u32> {
        let mut px = vec![DARK; (SIDE * SIDE) as usize];
        if let Some(shade) = shade(brush) {
            fill_rect(
                &shade,
                Rect::new(0.0, 0.0, SIDE as f32, SIDE as f32),
                Over {
                    alpha: 1.0,
                    mode: BlendMode::Normal,
                },
                &mut Band::whole(&mut px),
                SIDE,
                ClipBox::surface(SIDE, SIDE),
                &mut Vec::new(),
            );
        }
        px
    }

    const DARK: u32 = 0xFF10_1010;

    fn at(px: &[u32], x: u32, y: u32) -> u32 {
        px[(y * SIDE + x) as usize]
    }

    fn red(px: u32) -> u32 {
        (px >> 16) & 0xFF
    }

    fn line(x: f32, y: f32) -> LinearGradient {
        LinearGradient::new(Point::new(0.0, 0.0), Point::new(x, y))
    }

    #[test]
    fn a_ramp_along_either_axis_is_the_same_ramp() {
        for alpha in [255, 128] {
            let across = painted(line(SIDE as f32, 0.0).with_stops(&two(alpha)));
            let down = painted(line(0.0, SIDE as f32).with_stops(&two(alpha)));
            for y in 0..SIDE {
                for x in 0..SIDE {
                    assert_eq!(at(&across, x, y), at(&down, y, x), "{x}, {y}, {alpha}");
                }
            }
            assert!(red(at(&across, 0, 0)) > red(at(&across, SIDE - 1, 0)));
        }
    }

    #[test]
    fn an_angled_ramp_is_level_across_its_axis() {
        let px = painted(line(SIDE as f32, SIDE as f32).with_stops(&two(128)));
        for y in 0..SIDE {
            for x in 0..SIDE {
                assert_eq!(at(&px, x, y), at(&px, y, x), "{x}, {y}");
            }
        }
    }

    #[test]
    fn a_radial_runs_from_its_centre_to_its_edge() {
        let middle = Point::new(32.5, 32.5);
        let px = painted(RadialGradient::new(middle, 20.0).with_stops(&two(255)));
        assert!(red(at(&px, 32, 32)) > 200);
        assert_eq!(at(&px, 0, 0), pack(two(255)[1].color), "past the edge");
        assert_eq!(at(&px, 32, 12), at(&px, 12, 32), "the same all round");
    }

    #[test]
    fn spreading_repeats_or_turns_back() {
        let ramp = line(16.0, 0.0).with_stops(&two(255));
        let again = painted(ramp.clone().spread(GradientSpread::Repeat));
        let back = painted(ramp.spread(GradientSpread::Reflect));
        for x in 0..16 {
            assert_eq!(at(&again, x, 0), at(&again, x + 16, 0), "{x}");
            assert_eq!(at(&back, x, 0), at(&back, 31 - x, 0), "{x}");
            assert_eq!(at(&back, x, 0), at(&back, x + 32, 0), "{x}");
        }
        assert_ne!(at(&back, 15, 0), at(&back, 0, 0));
    }

    #[test]
    fn a_start_circle_holds_the_first_colour_inside() {
        let middle = Point::new(32.0, 32.0);
        let ring = RadialGradient::new(middle, 24.0).start_circle(middle, 12.0);
        let px = painted(ring.with_stops(&two(255)));
        assert_eq!(at(&px, 32, 32), pack(two(255)[0].color));
        assert_eq!(at(&px, 32, 24), pack(two(255)[0].color));
        assert_ne!(at(&px, 32, 14), pack(two(255)[0].color));
        assert_eq!(at(&px, 32, 2), pack(two(255)[1].color));
    }

    #[test]
    fn a_focal_point_is_where_the_ramp_starts_and_the_circle_where_it_ends() {
        let ball = RadialGradient::new(Point::new(32.0, 32.0), 24.0)
            .start_circle(Point::new(22.5, 22.5), 0.0)
            .with_stops(&two(255));
        let px = painted(ball);
        assert!(red(at(&px, 22, 22)) > 235);
        for (x, y) in [(32, 7), (57, 32), (32, 57), (7, 32)] {
            assert_eq!(at(&px, x, y), pack(two(255)[1].color), "{x}, {y}");
        }
        for (x, y) in [(32, 10), (53, 32), (32, 53), (10, 32)] {
            assert_ne!(at(&px, x, y), pack(two(255)[1].color), "{x}, {y}");
        }
    }

    #[test]
    fn two_circles_apart_paint_only_the_cone_between_them() {
        let cone = RadialGradient::new(Point::new(48.0, 32.0), 8.0)
            .start_circle(Point::new(16.0, 32.0), 4.0)
            .with_stops(&two(255));
        let px = painted(cone);
        assert_eq!(at(&px, 2, 2), DARK, "beside the cone");
        assert_eq!(
            at(&px, 60, 32),
            pack(two(255)[1].color),
            "past the second circle"
        );
        assert!(red(at(&px, 24, 32)) > red(at(&px, 40, 32)), "along it");
    }

    #[test]
    fn a_conic_goes_clockwise_from_its_angle() {
        let middle = Point::new(32.0, 32.0);
        let wheel = ConicGradient::new(middle, 0.0).with_stops(&two(255));
        let px = painted(wheel.clone());
        let [right, down, left, up] = [(60, 33), (31, 60), (4, 30), (33, 4)];
        let reds = [right, down, left, up].map(|(x, y)| red(at(&px, x, y)));
        assert!(reds.is_sorted_by(|a, b| a > b), "{reds:?}");
        let px = painted(wheel.sweep(-TAU));
        let reds = [(60, 30), up, left, down].map(|(x, y)| red(at(&px, x, y)));
        assert!(reds.is_sorted_by(|a, b| a > b), "{reds:?}");
    }

    #[test]
    fn premultiplied_stops_fade_in_their_own_colour() {
        let stops = [
            GradientStop::new(0.0, Color::rgb(255, 0, 0)),
            GradientStop::new(1.0, Color::rgba(0, 0, 0, 0)),
        ];
        let plain = colors(&stops, false).expect("stops");
        let mixed = colors(&stops, true).expect("stops");
        assert!(red(plain[128]) < 200);
        assert_eq!(red(mixed[128]), 255);
        assert_eq!(plain[128] >> 24, mixed[128] >> 24);
    }

    #[test]
    fn stops_out_of_order_hold_at_the_one_before() {
        let (white, black) = (Color::rgb(255, 255, 255), Color::rgb(0, 0, 0));
        let stops = [(0.5, black), (0.2, white), (1.0, white)];
        let stops = stops.map(|(at, color)| GradientStop::new(at, color));
        let table = colors(&stops, false).expect("stops");
        assert_eq!((table[0], table[500]), (pack(black), pack(black)));
        assert_eq!((table[600], table[1023]), (pack(white), pack(white)));
    }

    #[test]
    fn a_gradient_of_no_size_paints_nothing() {
        let here = Point::new(8.0, 8.0);
        assert!(shade(LinearGradient::new(here, here).with_stops(&two(255))).is_none());
        assert!(shade(RadialGradient::new(here, 0.0).with_stops(&two(255))).is_none());
        let same = RadialGradient::new(here, 4.0).start_circle(here, 4.0);
        assert!(shade(same.with_stops(&two(255))).is_none());
        let flat = line(9.0, 0.0).transform(Transform::scale(1.0, 0.0));
        assert!(shade(flat.with_stops(&two(255))).is_none());
        assert!(shade(line(9.0, 0.0)).is_none(), "no stops");
    }

    #[test]
    fn a_path_takes_the_colours_a_rect_does() {
        let shade = shade(line(SIDE as f32, 20.0).with_stops(&two(200))).expect("a line");
        let over = Over {
            alpha: 1.0,
            mode: BlendMode::Normal,
        };
        let area = Rect::new(4.0, 4.0, 40.0, 40.0);
        let clip = ClipBox::surface(SIDE, SIDE);
        let mut rect = vec![DARK; (SIDE * SIDE) as usize];
        let mut path = rect.clone();
        let mut places = Vec::new();
        fill_rect(
            &shade,
            area,
            over,
            &mut Band::whole(&mut rect),
            SIDE,
            clip,
            &mut places,
        );
        let outline = Path::rounded_rect(area, 0.0);
        let mut scratch = PathScratch::default();
        fill_path(
            &shade,
            &outline,
            over,
            &mut Band::whole(&mut path),
            SIDE,
            clip,
            &mut scratch,
        );
        assert_eq!(rect, path);
    }
}
