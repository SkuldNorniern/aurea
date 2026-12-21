//! Paths in world units: the EMF+ path object, and the shapes the draw records make.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use super::super::player::Player;
use super::super::read::{f32le, i16le, u16le, u32le};
use super::super::target::{FillRule, Path, Segment};
use alloc::vec::Vec;
use aurea_raster::math::double as m;
use core::f64::consts::{FRAC_PI_2, TAU};
use core::iter::repeat_n;

pub(super) type P = (f64, f64);

#[derive(Clone, Copy, Debug)]
pub(super) enum Seg {
    Move(P),
    Line(P),
    Cubic(P, P, P),
    Close,
}

/// A path before the transform to output pixels.
#[derive(Clone, Debug, Default)]
pub(super) struct Wp {
    pub segs: Vec<Seg>,
    pub winding: bool,
}

/// Points read for a record or path object: `flags` bit 0x4000 means 16-bit, 0x0800 relative.
pub(super) fn read_points(d: &[u8], at: &mut usize, n: usize, flags: u16) -> Option<Vec<P>> {
    // the smallest a point can be in the file: two relative bytes, 16-bit or float pairs
    let least = if flags & 0x0800 != 0 {
        2
    } else if flags & 0x4000 != 0 {
        4
    } else {
        8
    };
    if n > d.len().saturating_sub(*at) / least {
        return None;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(n).ok()?;
    if flags & 0x0800 != 0 {
        let (mut x, mut y) = (0i32, 0i32);
        for _ in 0..n {
            x = x.saturating_add(rel_int(d, at)?);
            y = y.saturating_add(rel_int(d, at)?);
            out.push((f64::from(x), f64::from(y)));
        }
    } else if flags & 0x4000 != 0 {
        for _ in 0..n {
            out.push((f64::from(i16le(d, *at)?), f64::from(i16le(d, *at + 2)?)));
            *at += 4;
        }
    } else {
        for _ in 0..n {
            out.push((f64::from(f32le(d, *at)?), f64::from(f32le(d, *at + 4)?)));
            *at += 8;
        }
    }
    Some(out)
}

/// One variable-length signed integer: 7 bits in one byte, or 15 bits in two with the top bit set.
fn rel_int(d: &[u8], at: &mut usize) -> Option<i32> {
    let b = i32::from(*d.get(*at)?);
    if b & 0x80 != 0 {
        let v = ((b & 0x7F) << 8) | i32::from(*d.get(*at + 1)?);
        *at += 2;
        Some(if v & 0x4000 != 0 { v - 0x8000 } else { v })
    } else {
        *at += 1;
        Some(if b & 0x40 != 0 { b - 0x80 } else { b })
    }
}

/// The EMF+ path object: points, then one type byte each, or runs of them.
pub(super) fn parse(d: &[u8]) -> Option<Wp> {
    let n = u32le(d, 4)? as usize;
    let flags = u16le(d, 8)?;
    if n > d.len() {
        return None;
    }
    let mut at = 12;
    let pts = read_points(d, &mut at, n, flags)?;
    let mut types = Vec::with_capacity(n);
    if flags & 0x1000 != 0 {
        while types.len() < n {
            let (head, ty) = (*d.get(at)?, *d.get(at + 1)?);
            at += 2;
            let bezier = head & 0x80 != 0;
            let run = usize::from(head & 0x3F);
            let ty = if bezier { (ty & !0xF) | 3 } else { ty };
            types.extend(repeat_n(ty, run.min(n - types.len())));
            if run == 0 {
                return None;
            }
        }
    } else {
        types.extend_from_slice(d.get(at..at.checked_add(n)?)?);
    }
    let mut wp = Wp::default();
    let (mut open, mut cur) = (false, (0.0, 0.0));
    let mut i = 0;
    while i < n {
        let kind = types[i] & 0x0F;
        let mut closes = types[i] & 0x80 != 0;
        match kind {
            0 => {
                wp.segs.push(Seg::Move(pts[i]));
                open = true;
                cur = pts[i];
            }
            1 => {
                if !open {
                    wp.segs.push(Seg::Move(cur));
                    open = true;
                }
                wp.segs.push(Seg::Line(pts[i]));
                cur = pts[i];
            }
            3 if i + 2 < n => {
                if !open {
                    wp.segs.push(Seg::Move(cur));
                    open = true;
                }
                wp.segs.push(Seg::Cubic(pts[i], pts[i + 1], pts[i + 2]));
                cur = pts[i + 2];
                closes = types[i + 2] & 0x80 != 0;
                i += 2;
            }
            _ => {}
        }
        if closes && open {
            wp.segs.push(Seg::Close);
            open = false;
        }
        i += 1;
    }
    Some(wp)
}

impl Wp {
    pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Self {
        let (x0, x1) = (x.min(x + w), x.max(x + w));
        let (y0, y1) = (y.min(y + h), y.max(y + h));
        Self {
            segs: alloc::vec![
                Seg::Move((x0, y0)),
                Seg::Line((x1, y0)),
                Seg::Line((x1, y1)),
                Seg::Line((x0, y1)),
                Seg::Close,
            ],
            winding: true,
        }
    }

    pub fn poly(pts: &[P], close: bool) -> Self {
        let mut wp = Self::default();
        for (i, &p) in pts.iter().enumerate() {
            wp.segs
                .push(if i == 0 { Seg::Move(p) } else { Seg::Line(p) });
        }
        if close && !pts.is_empty() {
            wp.segs.push(Seg::Close);
        }
        wp
    }

    pub fn beziers(pts: &[P]) -> Self {
        let mut wp = Self::default();
        if let Some((&first, rest)) = pts.split_first() {
            wp.segs.push(Seg::Move(first));
            for c in rest.chunks_exact(3) {
                wp.segs.push(Seg::Cubic(c[0], c[1], c[2]));
            }
        }
        wp
    }

    pub fn ellipse(x: f64, y: f64, w: f64, h: f64) -> Self {
        let mut wp = Self::default();
        let c = (x + w / 2.0, y + h / 2.0);
        arc_segs(
            &mut wp.segs,
            c,
            (w.abs() / 2.0, h.abs() / 2.0),
            0.0,
            TAU,
            true,
        );
        wp.segs.push(Seg::Close);
        wp
    }

    /// The arc of the ellipse in the rectangle, angles in degrees clockwise from the x axis as
    /// seen on the ellipse, as an open arc or a pie to the centre.
    pub fn arc(x: f64, y: f64, w: f64, h: f64, start: f64, sweep: f64, pie: bool) -> Self {
        let mut wp = Self::default();
        let c = (x + w / 2.0, y + h / 2.0);
        let r = (w.abs() / 2.0, h.abs() / 2.0);
        if r.0 <= 0.0 || r.1 <= 0.0 {
            return wp;
        }
        let sweep = sweep.clamp(-360.0, 360.0);
        let a0 = param(start, r);
        let a1 = param(start + sweep, r);
        let mut delta = a1 - a0;
        if sweep >= 360.0 || sweep <= -360.0 {
            delta = if sweep > 0.0 { TAU } else { -TAU };
        } else if sweep >= 0.0 {
            while delta < 0.0 {
                delta += TAU;
            }
        } else {
            while delta > 0.0 {
                delta -= TAU;
            }
        }
        if pie {
            wp.segs.push(Seg::Move(c));
            arc_segs(&mut wp.segs, c, r, a0, delta, false);
            wp.segs.push(Seg::Close);
        } else {
            arc_segs(&mut wp.segs, c, r, a0, delta, true);
        }
        wp
    }

    /// A cardinal spline through `pts`: segments `from` for `count` of them (all when closed).
    pub fn spline(pts: &[P], tension: f64, closed: bool, from: usize, count: usize) -> Self {
        let mut wp = Self::default();
        let n = pts.len();
        if n < 2 {
            return wp;
        }
        let tangent = |i: usize| {
            let (prev, next) = if closed {
                (pts[(i + n - 1) % n], pts[(i + 1) % n])
            } else {
                (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)])
            };
            (tension * (next.0 - prev.0), tension * (next.1 - prev.1))
        };
        let (first, last) = if closed {
            (0, n)
        } else {
            (from, from.saturating_add(count))
        };
        if first >= n {
            return wp;
        }
        wp.segs.push(Seg::Move(pts[first]));
        for i in first..last.min(if closed { n } else { n - 1 }) {
            let j = if closed { (i + 1) % n } else { i + 1 };
            let (ti, tj) = (tangent(i), tangent(j));
            wp.segs.push(Seg::Cubic(
                (pts[i].0 + ti.0 / 3.0, pts[i].1 + ti.1 / 3.0),
                (pts[j].0 - tj.0 / 3.0, pts[j].1 - tj.1 / 3.0),
                pts[j],
            ));
        }
        if closed {
            wp.segs.push(Seg::Close);
        }
        wp
    }

    pub fn bounds(&self) -> Option<[f64; 4]> {
        let mut b: Option<[f64; 4]> = None;
        let mut add = |p: P| {
            let r = b.get_or_insert([p.0, p.1, p.0, p.1]);
            r[0] = r[0].min(p.0);
            r[1] = r[1].min(p.1);
            r[2] = r[2].max(p.0);
            r[3] = r[3].max(p.1);
        };
        for s in &self.segs {
            match *s {
                Seg::Move(a) | Seg::Line(a) => add(a),
                Seg::Cubic(a, c, e) => {
                    add(a);
                    add(c);
                    add(e);
                }
                Seg::Close => {}
            }
        }
        b
    }

    pub fn to_output(&self, p: &Player<'_>) -> Path {
        let pt = |a: P| p.pt(a.0, a.1);
        Path {
            segments: self
                .segs
                .iter()
                .map(|s| match *s {
                    Seg::Move(a) => Segment::Move(pt(a)),
                    Seg::Line(a) => Segment::Line(pt(a)),
                    Seg::Cubic(a, b, c) => Segment::Cubic(pt(a), pt(b), pt(c)),
                    Seg::Close => Segment::Close,
                })
                .collect(),
            fill_rule: if self.winding {
                FillRule::NonZero
            } else {
                FillRule::EvenOdd
            },
        }
    }
}

/// The ellipse parameter at the ray angle `deg` from the centre.
fn param(deg: f64, r: P) -> f64 {
    let a = deg.to_radians();
    m::atan2(r.0 * m::sin(a), r.1 * m::cos(a))
}

/// Cubics for the ellipse piece from parameter `a0` for `sweep` radians.
fn arc_segs(out: &mut Vec<Seg>, c: P, r: P, a0: f64, sweep: f64, lead_move: bool) {
    let at = |a: f64| (c.0 + r.0 * m::cos(a), c.1 + r.1 * m::sin(a));
    let d = |a: f64| (-r.0 * m::sin(a), r.1 * m::cos(a));
    let s = at(a0);
    out.push(if lead_move {
        Seg::Move(s)
    } else {
        Seg::Line(s)
    });
    let pieces = m::ceil(sweep.abs() / FRAC_PI_2 - 1e-9).max(1.0) as usize;
    let step = sweep / pieces as f64;
    let k = 4.0 / 3.0 * m::tan(step / 4.0);
    for i in 0..pieces {
        let (p0, p1) = (a0 + step * i as f64, a0 + step * (i + 1) as f64);
        let (q0, q1, d0, d1) = (at(p0), at(p1), d(p0), d(p1));
        out.push(Seg::Cubic(
            (q0.0 + k * d0.0, q0.1 + k * d0.1),
            (q1.0 - k * d1.0, q1.1 - k * d1.1),
            q1,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: f32) -> [u8; 4] {
        v.to_le_bytes()
    }

    fn object(flags: u16, points: &[u8], types: &[u8], n: u32) -> Vec<u8> {
        let mut d = 0xDBC0_1002_u32.to_le_bytes().to_vec();
        d.extend_from_slice(&n.to_le_bytes());
        d.extend_from_slice(&flags.to_le_bytes());
        d.extend_from_slice(&[0, 0]);
        d.extend_from_slice(points);
        d.extend_from_slice(types);
        d
    }

    #[test]
    fn compressed_and_float_points_read_the_same() {
        let mut float = Vec::new();
        for v in [1.0, 2.0, 30.0, 4.0, 5.0, 60.0] {
            float.extend_from_slice(&f(v));
        }
        let small: Vec<u8> = [1i16, 2, 30, 4, 5, 60]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let a = parse(&object(0, &float, &[0, 1, 0x81], 3)).unwrap();
        let b = parse(&object(0x4000, &small, &[0, 1, 0x81], 3)).unwrap();
        assert_eq!(ends(&a), ends(&b));
        assert_eq!(ends(&a), [(1.0, 2.0), (30.0, 4.0), (5.0, 60.0)]);
        assert!(matches!(a.segs.last(), Some(Seg::Close)));
    }

    fn ends(wp: &Wp) -> Vec<P> {
        wp.segs
            .iter()
            .filter_map(|s| match *s {
                Seg::Move(p) | Seg::Line(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn relative_points_accumulate() {
        // 10,20 then +5,-3 (7-bit) then +300,0 (15-bit)
        let pts = [10u8, 20, 5, 0x7D, 0x81, 0x2C, 0];
        let wp = parse(&object(0x0800, &pts, &[0, 1, 1], 3)).unwrap();
        assert_eq!(ends(&wp), [(10.0, 20.0), (15.0, 17.0), (315.0, 17.0)]);
    }
}
