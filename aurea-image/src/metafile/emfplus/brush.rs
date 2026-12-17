//! EMF+ brushes: parsed once, turned into a target paint at each fill.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use super::super::player::Player;
use super::super::read::{f32le, u32le};
use super::super::state::Xform;
use super::super::target::{Gradient, GradientKind, Paint, Path, Point, Rgba, Tile, Wrap};
use super::{argb, image, matrix, path};
use crate::{Image, Limits};
use alloc::vec::Vec;

pub(super) enum Brush {
    Solid(Rgba),
    Hatch {
        style: u32,
        fore: Rgba,
        back: Rgba,
    },
    Texture {
        image: Image,
        xf: Xform,
    },
    /// Offset 0 to 1 runs across `rect`, in brush space.
    Linear {
        rect: [f64; 4],
        xf: Xform,
        stops: Vec<(f32, Rgba)>,
        wrap: Wrap,
    },
    /// Offset 0 at `center`, 1 at `radii` away, which a rectangle boundary reaches only midway
    /// along its sides.
    Radial {
        center: (f64, f64),
        radii: (f64, f64),
        xf: Xform,
        stops: Vec<(f32, Rgba)>,
    },
}

impl Brush {
    /// One colour standing for the brush, for text and pens that cannot take more.
    pub fn color(&self) -> Rgba {
        match self {
            Self::Solid(c) => *c,
            Self::Hatch { fore, .. } => *fore,
            Self::Texture { image, .. } => image
                .pixels
                .get(..4)
                .map_or([0, 0, 0, 255], |p| [p[0], p[1], p[2], p[3]]),
            Self::Linear { stops, .. } | Self::Radial { stops, .. } => {
                let (a, b) = (stops[0].1, stops[stops.len() - 1].1);
                [0, 1, 2, 3].map(|i| ((u16::from(a[i]) + u16::from(b[i])) / 2) as u8)
            }
        }
    }
}

pub(super) fn parse(d: &[u8], limits: &Limits) -> Option<Brush> {
    let b = d.get(8..)?;
    match u32le(d, 4)? {
        0 => Some(Brush::Solid(argb(b, 0)?)),
        1 => Some(Brush::Hatch {
            style: u32le(b, 0)?,
            fore: argb(b, 4)?,
            back: argb(b, 8)?,
        }),
        2 => {
            let flags = u32le(b, 0)?;
            let mut at = 8;
            let xf = if flags & 2 != 0 {
                at += 24;
                matrix(b, 8)?
            } else {
                Xform::ID
            };
            let image = image::parse_bitmap(b.get(at..)?, limits)?;
            Some(Brush::Texture { image, xf })
        }
        3 => radial(b),
        4 => linear(b),
        _ => None,
    }
}

/// Steps that stand in for one premultiplied blend between stops of different alpha, which GDI+
/// blends that way and the targets blend straight.
const ALPHA_STEPS: usize = 8;

fn premultiplied(stops: Vec<(f32, Rgba)>) -> Vec<(f32, Rgba)> {
    let mut out = Vec::with_capacity(stops.len());
    for (i, &(t0, c0)) in stops.iter().enumerate() {
        out.push((t0, c0));
        let Some(&(t1, c1)) = stops.get(i + 1) else {
            continue;
        };
        if c0[3] == c1[3] {
            continue;
        }
        for s in 1..ALPHA_STEPS {
            let k = s as f32 / ALPHA_STEPS as f32;
            let a = f32::from(c0[3]) + (f32::from(c1[3]) - f32::from(c0[3])) * k;
            let mix = |ch: usize| {
                let (p0, p1) = (
                    f32::from(c0[ch]) * f32::from(c0[3]),
                    f32::from(c1[ch]) * f32::from(c1[3]),
                );
                if a <= 0.0 {
                    0
                } else {
                    ((p0 + (p1 - p0) * k) / a + 0.5).min(255.0) as u8
                }
            };
            out.push((
                t0 + (t1 - t0) * k,
                [mix(0), mix(1), mix(2), (a + 0.5) as u8],
            ));
        }
    }
    out
}

fn wrap_of(mode: u32) -> Wrap {
    match mode {
        0 | 2 => Wrap::Repeat,
        1 | 3 => Wrap::Reflect,
        _ => Wrap::Pad,
    }
}

/// Preset colours or blend factors after the fixed part, as stops at `positions`. `end` is the
/// colour at factor 1 and `start` at factor 0.
fn blend(b: &[u8], flags: u32, at: usize, start: Rgba, end: Rgba) -> Option<Vec<(f32, Rgba)>> {
    let lerp = |f: f32| {
        [0, 1, 2, 3].map(|i| {
            let (x, y) = (f32::from(start[i]), f32::from(end[i]));
            (x + (y - x) * f.clamp(0.0, 1.0) + 0.5) as u8
        })
    };
    if flags & 0x0C == 0 {
        return Some(alloc::vec![(0.0, start), (1.0, end)]);
    }
    let n = u32le(b, at)? as usize;
    if n == 0 || n > b.len() {
        return None;
    }
    let pos = |i: usize| f32le(b, at + 4 + i * 4);
    let val = at + 4 + n * 4;
    let mut stops = Vec::with_capacity(n);
    for i in 0..n {
        stops.push((
            pos(i)?,
            if flags & 4 != 0 {
                argb(b, val + i * 4)?
            } else {
                lerp(f32le(b, val + i * 4)?)
            },
        ));
    }
    Some(stops)
}

fn linear(b: &[u8]) -> Option<Brush> {
    let flags = u32le(b, 0)?;
    let rect = [
        f64::from(f32le(b, 8)?),
        f64::from(f32le(b, 12)?),
        f64::from(f32le(b, 16)?),
        f64::from(f32le(b, 20)?),
    ];
    let (start, end) = (argb(b, 24)?, argb(b, 28)?);
    let mut at = 40;
    let xf = if flags & 2 != 0 {
        at += 24;
        matrix(b, 40)?
    } else {
        Xform::ID
    };
    Some(Brush::Linear {
        rect,
        xf,
        stops: premultiplied(blend(b, flags, at, start, end)?),
        wrap: wrap_of(u32le(b, 4)?),
    })
}

fn radial(b: &[u8]) -> Option<Brush> {
    let flags = u32le(b, 0)?;
    let center_color = argb(b, 8)?;
    let center = (f64::from(f32le(b, 12)?), f64::from(f32le(b, 16)?));
    let n = u32le(b, 20)? as usize;
    if n == 0 || n > b.len() {
        return None;
    }
    let mut sum = [0u32; 4];
    for i in 0..n {
        let c = argb(b, 24 + i * 4)?;
        for (s, v) in sum.iter_mut().zip(c) {
            *s += u32::from(v);
        }
    }
    let surround = sum.map(|s| (s / n as u32) as u8);
    let mut at = 24 + n * 4;
    let bounds = if flags & 1 != 0 {
        let size = u32le(b, at)? as usize;
        let data = b.get(at + 4..at.checked_add(4)?.checked_add(size)?)?;
        at += 4 + size;
        path::parse(data)?.bounds()?
    } else {
        let count = u32le(b, at)? as usize;
        let mut p = at + 4;
        let pts = path::read_points(b, &mut p, count, 0)?;
        at = p;
        path::Wp::poly(&pts, false).bounds()?
    };
    let xf = if flags & 2 != 0 {
        let m = matrix(b, at)?;
        at += 24;
        m
    } else {
        Xform::ID
    };
    // blend positions run from the boundary (0) to the centre (1)
    let mut stops = blend(b, flags, at, surround, center_color)?;
    for s in &mut stops {
        s.0 = 1.0 - s.0;
    }
    stops.reverse();
    let stops = premultiplied(stops);
    let radii = (
        (center.0 - bounds[0]).max(bounds[2] - center.0).max(1e-6),
        (center.1 - bounds[1]).max(bounds[3] - center.1).max(1e-6),
    );
    Some(Brush::Radial {
        center,
        radii,
        xf,
        stops,
    })
}

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

fn hatch_on(style: u32, x: usize, y: usize) -> bool {
    let percent = |pct: usize| usize::from(BAYER[y % 4][x % 4]) * 100 < pct * 16;
    match style {
        0 => y == 0,
        1 => x == 0,
        2 => x == y,
        3 => x + y == 7,
        4 => x == 0 || y == 0,
        5 => x == y || x + y == 7,
        6 => percent(5),
        7 => percent(10),
        8 => percent(20),
        9 => percent(25),
        10 => percent(30),
        11 => percent(40),
        12 => percent(50),
        13 => percent(60),
        14 => percent(70),
        15 => percent(75),
        16 => percent(80),
        17 => percent(90),
        18 => (x + 8 - y).is_multiple_of(4),
        19 => (x + y).is_multiple_of(4),
        20 => (x + 8 - y) % 4 < 2,
        21 => (x + y) % 4 < 2,
        22 => (x + 8 - y) % 8 < 3,
        23 => (x + y) % 8 < 3,
        24 => x.is_multiple_of(4),
        25 => y.is_multiple_of(4),
        26 => x.is_multiple_of(2),
        27 => y.is_multiple_of(2),
        28 => x % 4 < 2,
        29 => y % 4 < 2,
        48 => x.is_multiple_of(4) || y.is_multiple_of(4),
        49 => (x + y).is_multiple_of(2),
        50 => (x / 4 + y / 4).is_multiple_of(2),
        _ => percent(25),
    }
}

/// Fills `path` with `brush`.
pub(super) fn fill(p: &mut Player<'_>, brush: &Brush, path: &Path) {
    p.sync_clip();
    match brush {
        Brush::Solid(c) => {
            if c[3] != 0 {
                p.target.fill_path(path, &Paint::Solid(*c));
            }
        }
        Brush::Hatch { style, fore, back } => {
            let mut tile = Vec::with_capacity(8 * 8 * 4);
            for y in 0..8 {
                for x in 0..8 {
                    tile.extend_from_slice(if hatch_on(*style, x, y) { fore } else { back });
                }
            }
            let paint = Paint::Tile(Tile {
                width: 8,
                height: 8,
                rgba: &tile,
                origin: Point::new(0.0, 0.0),
            });
            p.target.fill_path(path, &paint);
        }
        Brush::Texture { image, xf } => {
            let t = xf.then(&p.full);
            let (o, sx, sy) = (t.apply(0.0, 0.0), t.scale_x(), t.scale_y());
            let resized;
            let (w, h, rgba) = if (sx - 1.0).abs() < 0.02 && (sy - 1.0).abs() < 0.02 {
                (image.width, image.height, &image.pixels)
            } else {
                if !p.spend(image.pixels.len() / 16) {
                    return;
                }
                resized = scaled(image, sx, sy);
                (resized.0, resized.1, &resized.2)
            };
            let tile = Tile {
                width: w,
                height: h,
                rgba,
                origin: Point::new(o.0 as f32, o.1 as f32),
            };
            p.target.fill_path(path, &Paint::Tile(tile));
        }
        Brush::Linear {
            rect,
            xf,
            stops,
            wrap,
        } => {
            let t = xf.then(&p.full);
            let (ox, oy) = t.apply(rect[0], rect[1]);
            let (ax, ay) = t.apply_vec(rect[2], 0.0);
            let (bx, by) = t.apply_vec(0.0, if rect[3] == 0.0 { 1.0 } else { rect[3] });
            let g = Gradient {
                kind: GradientKind::Linear,
                origin: Point::new(ox as f32, oy as f32),
                axis_x: Point::new(ax as f32, ay as f32),
                axis_y: Point::new(bx as f32, by as f32),
                stops,
                wrap: *wrap,
            };
            p.target.fill_path(path, &Paint::Gradient(g));
        }
        Brush::Radial {
            center,
            radii,
            xf,
            stops,
        } => {
            let t = xf.then(&p.full);
            let (ox, oy) = t.apply(center.0, center.1);
            let (ax, ay) = t.apply_vec(radii.0, 0.0);
            let (bx, by) = t.apply_vec(0.0, radii.1);
            let g = Gradient {
                kind: GradientKind::Radial,
                origin: Point::new(ox as f32, oy as f32),
                axis_x: Point::new(ax as f32, ay as f32),
                axis_y: Point::new(bx as f32, by as f32),
                stops,
                wrap: Wrap::Pad,
            };
            p.target.fill_path(path, &Paint::Gradient(g));
        }
    }
}

/// `image` resampled by `sx` across and `sy` down, nearest.
fn scaled(image: &Image, sx: f64, sy: f64) -> (u32, u32, Vec<u8>) {
    let w = ((f64::from(image.width) * sx + 0.5) as u32).clamp(1, 2048);
    let h = ((f64::from(image.height) * sy + 0.5) as u32).clamp(1, 2048);
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let sy = (u64::from(y) * u64::from(image.height) / u64::from(h)) as usize;
        for x in 0..w {
            let sx = (u64::from(x) * u64::from(image.width) / u64::from(w)) as usize;
            let at = (sy * image.width as usize + sx) * 4;
            out.extend_from_slice(&image.pixels[at..at + 4]);
        }
    }
    (w, h, out)
}
