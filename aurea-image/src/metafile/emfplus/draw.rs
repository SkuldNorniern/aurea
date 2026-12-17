//! The EMF+ drawing records.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::too_many_lines
)]

use super::super::player::Player;
use super::super::read::{f32le, u32le};
use super::super::target::{FillRule, Path, Point, Segment};
use super::brush::{self, Brush};
use super::path::{P, Wp, read_points};
use super::pen::Pen;
use super::region;
use super::{Plus, argb, read_rect};
use alloc::vec::Vec;

/// A record's element count, kept within what the record can hold.
fn count(d: &[u8], at: usize) -> Option<usize> {
    let n = u32le(d, at)? as usize;
    (n <= d.len()).then_some(n)
}

/// The whole output as a path.
fn whole(p: &Player<'_>) -> Path {
    let (w, h) = (p.out.0 as f32, p.out.1 as f32);
    Path {
        segments: alloc::vec![
            Segment::Move(Point::new(0.0, 0.0)),
            Segment::Line(Point::new(w, 0.0)),
            Segment::Line(Point::new(w, h)),
            Segment::Line(Point::new(0.0, h)),
            Segment::Close,
        ],
        fill_rule: FillRule::NonZero,
    }
}

fn float(d: &[u8], at: usize) -> Option<f64> {
    f32le(d, at).map(f64::from)
}

impl Plus {
    pub(super) fn draw(&self, p: &mut Player<'_>, ty: u16, flags: u16, d: &[u8]) -> Option<()> {
        self.sync(p);
        let small = flags & 0x4000 != 0;
        let id = u32::from(flags & 0xFF);
        let winding = flags & 0x0200 != 0;
        match ty {
            0x4009 => {
                let c = argb(d, 0)?;
                let all = whole(p);
                self.fill_out(p, &all, &Brush::Solid(c));
            }
            0x400A => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let n = count(d, 4)?;
                let mut at = 8;
                for _ in 0..n {
                    let [x, y, w, h] = read_rect(d, &mut at, small)?;
                    self.fill(p, &Wp::rect(x, y, w, h), &brush);
                }
            }
            0x400B => {
                let pen = self.pen_obj(id)?;
                let n = count(d, 0)?;
                let mut at = 4;
                for _ in 0..n {
                    let [x, y, w, h] = read_rect(d, &mut at, small)?;
                    self.stroke(p, &Wp::rect(x, y, w, h), &pen);
                }
            }
            0x400C => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let n = count(d, 4)?;
                let mut at = 8;
                let pts = read_points(d, &mut at, n, flags)?;
                let mut wp = Wp::poly(&pts, true);
                wp.winding = winding;
                self.fill(p, &wp, &brush);
            }
            0x400D => {
                let pen = self.pen_obj(id)?;
                let n = count(d, 0)?;
                let mut at = 4;
                let pts = read_points(d, &mut at, n, flags)?;
                self.stroke(p, &Wp::poly(&pts, flags & 0x2000 != 0), &pen);
            }
            0x400E => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let mut at = 4;
                let [x, y, w, h] = read_rect(d, &mut at, small)?;
                self.fill(p, &Wp::ellipse(x, y, w, h), &brush);
            }
            0x400F => {
                let pen = self.pen_obj(id)?;
                let mut at = 0;
                let [x, y, w, h] = read_rect(d, &mut at, small)?;
                self.stroke(p, &Wp::ellipse(x, y, w, h), &pen);
            }
            0x4010 => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let (start, sweep) = (float(d, 4)?, float(d, 8)?);
                let mut at = 12;
                let [x, y, w, h] = read_rect(d, &mut at, small)?;
                self.fill(p, &Wp::arc(x, y, w, h, start, sweep, true), &brush);
            }
            0x4011 | 0x4012 => {
                let pen = self.pen_obj(id)?;
                let (start, sweep) = (float(d, 0)?, float(d, 4)?);
                let mut at = 8;
                let [x, y, w, h] = read_rect(d, &mut at, small)?;
                let pie = ty == 0x4011;
                self.stroke(p, &Wp::arc(x, y, w, h, start, sweep, pie), &pen);
            }
            0x4013 => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let node = self.region_obj(id)?;
                let list = region::to_paths(&node, p);
                if let [one] = list.as_slice() {
                    self.fill_out(p, one, &brush);
                } else {
                    let saved = p.dc.clip.clone();
                    for part in list {
                        p.push_clip(part);
                    }
                    let all = whole(p);
                    self.fill_out(p, &all, &brush);
                    p.dc.clip = saved;
                    p.clip_dirty = true;
                }
            }
            0x4014 => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let wp = self.path_obj(id)?;
                self.fill(p, &wp, &brush);
            }
            0x4015 => {
                let pen = self.pen_obj(u32le(d, 0)?)?;
                let wp = self.path_obj(id)?;
                self.stroke(p, &wp, &pen);
            }
            0x4016 => {
                let brush = self.brush(flags, u32le(d, 0)?)?;
                let tension = float(d, 4)?;
                let n = count(d, 8)?;
                let mut at = 12;
                let pts = read_points(d, &mut at, n, flags)?;
                let mut wp = Wp::spline(&pts, tension, true, 0, 0);
                wp.winding = winding;
                self.fill(p, &wp, &brush);
            }
            0x4017 => {
                let pen = self.pen_obj(id)?;
                let tension = float(d, 0)?;
                let n = count(d, 4)?;
                let mut at = 8;
                let pts = read_points(d, &mut at, n, flags)?;
                self.stroke(p, &Wp::spline(&pts, tension, true, 0, 0), &pen);
            }
            0x4018 => {
                let pen = self.pen_obj(id)?;
                let tension = float(d, 0)?;
                let (offset, segs) = (u32le(d, 4)? as usize, u32le(d, 8)? as usize);
                let n = count(d, 12)?;
                let mut at = 16;
                let pts = read_points(d, &mut at, n, flags)?;
                self.stroke(p, &Wp::spline(&pts, tension, false, offset, segs), &pen);
            }
            0x4019 => {
                let pen = self.pen_obj(id)?;
                let n = count(d, 0)?;
                let mut at = 4;
                let pts: Vec<P> = read_points(d, &mut at, n, flags)?;
                self.stroke(p, &Wp::beziers(&pts), &pen);
            }
            0x401A => self.draw_image(p, flags, d)?,
            0x401B => self.draw_image_points(p, flags, d)?,
            0x401C => self.draw_string(p, flags, d)?,
            0x4036 => self.draw_driver_string(p, flags, d)?,
            _ => {}
        }
        Some(())
    }

    /// Fills a world path.
    fn fill(&self, p: &mut Player<'_>, wp: &Wp, brush: &Brush) {
        if wp.segs.is_empty() || !p.spend(wp.segs.len()) {
            return;
        }
        let out = wp.to_output(p);
        brush::fill(p, brush, &out);
    }

    /// Fills a path that is in output pixels already.
    fn fill_out(&self, p: &mut Player<'_>, out: &Path, brush: &Brush) {
        if p.spend(out.segments.len()) {
            brush::fill(p, brush, out);
        }
    }

    /// Strokes a world path with a pen.
    fn stroke(&self, p: &mut Player<'_>, wp: &Wp, pen: &Pen) {
        if wp.segs.is_empty() || !p.spend(wp.segs.len()) {
            return;
        }
        let out = wp.to_output(p);
        let stroke = pen.stroke(p, self.dpi);
        if stroke.color[3] == 0 {
            return;
        }
        p.sync_clip();
        p.target.stroke_path(&out, &stroke);
    }
}
