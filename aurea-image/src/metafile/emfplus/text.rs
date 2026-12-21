//! EMF+ fonts, string formats and the string draw calls.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use super::super::draw::utf16;
use super::super::player::Player;
use super::super::read::{f32le, u32le};
use super::super::target::{Font, HAlign, Point, TextRun, VAlign};
use super::{Plus, matrix, unit_scale};
use alloc::string::String;
use alloc::vec::Vec;
use aurea_raster::math::double as m;

/// Line height as a multiple of the em, when the font gives no metrics.
const LINE: f64 = 1.15;
/// What GDI+ leaves under the last line when it is centred or at the bottom, in ems.
const BOTTOM_PAD: f64 = 0.13;

pub(super) struct FontObj {
    em: f64,
    unit: u32,
    style: u32,
    name: String,
}

#[derive(Clone, Copy)]
pub(super) struct Format {
    flags: u32,
    align: u32,
    line_align: u32,
    /// Space before and after each line, in ems.
    lead: f64,
    trail: f64,
}

impl Default for Format {
    /// GDI+'s default format: near on both axes, with a sixth of an em at each line end.
    fn default() -> Self {
        Self {
            flags: 0,
            align: 0,
            line_align: 0,
            lead: 1.0 / 6.0,
            trail: 1.0 / 6.0,
        }
    }
}

pub(super) fn parse_font(d: &[u8]) -> Option<FontObj> {
    let n = u32le(d, 20)? as usize;
    let at = 24usize;
    let s = d.get(at..at.checked_add(n.checked_mul(2)?)?)?;
    Some(FontObj {
        em: f64::from(f32le(d, 4)?),
        unit: u32le(d, 8)?,
        style: u32le(d, 12)?,
        name: utf16(s.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]))),
    })
}

pub(super) fn parse_format(d: &[u8]) -> Option<Format> {
    Some(Format {
        flags: u32le(d, 4)?,
        align: u32le(d, 12)?,
        line_align: u32le(d, 16)?,
        lead: f64::from(f32le(d, 36)?),
        trail: f64::from(f32le(d, 40)?),
    })
}

impl Plus {
    /// The font's em in output pixels along the text's up direction.
    fn em_px(&self, p: &Player<'_>, f: &FontObj) -> f64 {
        let em = f.em.abs();
        if f.unit == 0 {
            em * p.full.scale_y()
        } else {
            em * unit_scale(f.unit, self.dpi.1) * self.world.scale_y() * p.base.scale_y()
        }
    }

    fn font_for(&self, p: &Player<'_>, f: &FontObj, angle: f32) -> Font {
        Font {
            face: f.name.clone(),
            size: self.em_px(p, f) as f32,
            weight: if f.style & 1 != 0 { 700 } else { 400 },
            italic: f.style & 2 != 0,
            underline: f.style & 4 != 0,
            strikeout: f.style & 8 != 0,
            angle,
        }
    }

    /// `DrawString`: lines of the string laid out in a rectangle by the format's alignments.
    pub(super) fn draw_string(&self, p: &mut Player<'_>, flags: u16, d: &[u8]) -> Option<()> {
        let brush = self.brush(flags, u32le(d, 0)?)?;
        let font = self.font_obj(u32::from(flags & 0xFF))?;
        let fmt = self.format_obj(u32le(d, 4)?).unwrap_or_default();
        let n = u32le(d, 8)? as usize;
        let r = [12, 16, 20, 24].map(|o| f32le(d, o).map(f64::from));
        let rect = [r[0]?, r[1]?, r[2]?, r[3]?];
        let bytes = d.get(28..28usize.checked_add(n.checked_mul(2)?)?)?;
        let text = utf16(
            bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]])),
        );
        if text.is_empty() || !p.spend(text.len()) {
            return Some(());
        }
        let (right, down) = (p.full.apply_vec(1.0, 0.0), p.full.apply_vec(0.0, 1.0));
        let unit = |v: (f64, f64)| {
            let l = m::hypot(v.0, v.1).max(1e-12);
            (v.0 / l, v.1 / l)
        };
        let (right, down) = (unit(right), unit(down));
        let angle = m::atan2(-right.1, right.0).to_degrees() as f32;
        let face = self.font_for(p, &font, angle);
        let rtl = fmt.flags & 1 != 0;
        let align = if rtl && fmt.align <= 2 {
            2 - fmt.align
        } else {
            fmt.align
        };
        let (ax, halign) = match align {
            1 => (rect[0] + rect[2] / 2.0, HAlign::Center),
            2 => (rect[0] + rect[2], HAlign::Right),
            _ => (rect[0], HAlign::Left),
        };
        let ay = match fmt.line_align {
            1 => rect[1] + rect[3] / 2.0,
            2 => rect[1] + rect[3],
            _ => rect[1],
        };
        let sideways = match align {
            1 => 0.0,
            2 => -fmt.trail,
            _ => fmt.lead,
        };
        let pad = match fmt.line_align {
            1 => BOTTOM_PAD / 2.0,
            2 => BOTTOM_PAD,
            _ => 0.0,
        };
        let (dx, dy) = (sideways * f64::from(face.size), -pad * f64::from(face.size));
        let anchor = p.pt(ax, ay);
        let anchor = Point::new(
            anchor.x + (right.0 * dx + down.0 * dy) as f32,
            anchor.y + (right.1 * dx + down.1 * dy) as f32,
        );
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        let count = lines.len() as f64;
        let lh = f64::from(face.size) * LINE;
        let color = brush.color();
        p.sync_clip();
        for (i, line) in lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let i = i as f64;
            let (shift, valign) = match fmt.line_align {
                1 => (i * lh - count * lh / 2.0, VAlign::Top),
                2 => ((i + 1.0 - count) * lh, VAlign::Bottom),
                _ => (i * lh, VAlign::Top),
            };
            let origin = Point::new(
                anchor.x + (down.0 * shift) as f32,
                anchor.y + (down.1 * shift) as f32,
            );
            p.target.draw_text(&TextRun {
                text: line,
                origin,
                font: &face,
                color,
                halign,
                valign,
                background: None,
                advances: None,
            });
        }
        Some(())
    }

    /// `DrawDriverString` with character codes: one run, each glyph's advance from the next
    /// position. Glyph indices cannot be mapped to characters and are skipped.
    pub(super) fn draw_driver_string(
        &self,
        p: &mut Player<'_>,
        flags: u16,
        d: &[u8],
    ) -> Option<()> {
        let brush = self.brush(flags, u32le(d, 0)?)?;
        let font = self.font_obj(u32::from(flags & 0xFF))?;
        let options = u32le(d, 4)?;
        let has_matrix = u32le(d, 8)? != 0;
        let n = u32le(d, 12)? as usize;
        if options & 1 == 0 || n == 0 || n > d.len() {
            return Some(());
        }
        let glyphs = d.get(16..16usize.checked_add(n.checked_mul(2)?)?)?;
        let text = utf16(
            glyphs
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]])),
        );
        // [MS-EMFPLUS] has no padding after the glyphs, but a 2-byte one is taken when the
        // record size says so
        let plain = 16 + n * 2;
        let tail = n * 8 + if has_matrix { 24 } else { 0 };
        let padded = plain.next_multiple_of(4);
        let mut at = if padded != plain && d.len() == padded + tail {
            padded
        } else {
            plain
        };
        if d.len() < at.checked_add(tail)? {
            return None;
        }
        let mut pos = Vec::new();
        pos.try_reserve_exact(n).ok()?;
        for _ in 0..n {
            pos.push((f64::from(f32le(d, at)?), f64::from(f32le(d, at + 4)?)));
            at += 8;
        }
        let xf = if has_matrix {
            matrix(d, at)?
        } else {
            super::super::state::Xform::ID
        };
        if !p.spend(n) {
            return Some(());
        }
        let out: Vec<Point> = pos
            .iter()
            .map(|&(x, y)| {
                let (x, y) = xf.apply(x, y);
                p.pt(x, y)
            })
            .collect();
        let (vx, vy) = {
            let a = xf.apply_vec(1.0, 0.0);
            p.full.apply_vec(a.0, a.1)
        };
        let angle = m::atan2(-vy, vx).to_degrees() as f32;
        let face = self.font_for(p, &font, angle);
        let mut advances: Vec<f32> = out
            .windows(2)
            .map(|w| m::hypot(f64::from(w[1].x - w[0].x), f64::from(w[1].y - w[0].y)) as f32)
            .collect();
        advances.push(face.size * 0.55);
        if advances.len() != text.chars().count() {
            return Some(());
        }
        p.sync_clip();
        p.target.draw_text(&TextRun {
            text: &text,
            origin: out[0],
            font: &face,
            color: brush.color(),
            halign: HAlign::Left,
            valign: VAlign::Baseline,
            background: None,
            advances: Some(&advances),
        });
        Some(())
    }
}
