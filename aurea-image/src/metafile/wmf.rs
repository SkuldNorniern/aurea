//! Windows Metafile records ([MS-WMF]) played onto the GDI machine.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::cognitive_complexity,
    clippy::too_many_lines
)]

use super::draw::{Alpha, dib_packed, latin1};
use super::player::{P, Player};
use super::read::{colorref, i16le, u16le, u32le};
use super::state::{Brush, FontSpec, Object, Pen};
use super::target::{Cap, Join};
use crate::{Error, Image};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::iter::from_fn;

const MAX_RECORDS: usize = 1 << 22;
const PLACEABLE: u32 = 0x9AC6_CDD7;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    /// The placeable header's bounding box and units to the inch.
    pub placeable: Option<([i32; 4], u32)>,
    /// Where the first record starts.
    pub records: usize,
}

pub(crate) fn header(b: &[u8]) -> Option<Header> {
    let (placeable, start) = if u32le(b, 0)? == PLACEABLE {
        let r = |at: usize| i16le(b, at).map(i32::from);
        let bbox = [r(6)?, r(8)?, r(10)?, r(12)?];
        (Some((bbox, u32::from(u16le(b, 14)?))), 22)
    } else {
        (None, 0)
    };
    let kind = u16le(b, start)?;
    let size = usize::from(u16le(b, start + 2)?);
    let version = u16le(b, start + 4)?;
    if !(kind == 1 || kind == 2) || size != 9 || !(version == 0x0100 || version == 0x0300) {
        return None;
    }
    Some(Header {
        placeable,

        records: start + size * 2,
    })
}

/// Walks the records: `(function, parameter bytes)` until the end record or a bad size.
fn records(b: &[u8], from: usize) -> impl Iterator<Item = (u16, &[u8])> {
    let mut at = from;
    from_fn(move || {
        let words = u32le(b, at)? as usize;
        let function = u16le(b, at + 4)?;
        let end = at.checked_add(words.checked_mul(2)?)?;
        if words < 3 || end > b.len() || function == 0 {
            return None;
        }
        let params = &b[at + 6..end];
        at = end;
        Some((function, params))
    })
}

impl Header {
    /// The window as left, top, right, bottom in logical units: the placeable box, or what the
    /// first window origin and extent records say.
    pub fn frame(&self, b: &[u8]) -> Option<[f64; 4]> {
        if let Some((bbox, _)) = self.placeable {
            let f = bbox.map(f64::from);
            if f[2] != f[0] && f[3] != f[1] {
                return Some(f);
            }
        }
        let (mut org, mut ext) = (None, None);
        for (function, d) in records(b, self.records) {
            let pair = || Some((f64::from(i16le(d, 2)?), f64::from(i16le(d, 0)?)));
            match function {
                0x020B if org.is_none() => org = pair(),
                0x020C if ext.is_none() => ext = pair(),
                _ => {}
            }
        }
        let (org, (w, h)) = (org.unwrap_or((0.0, 0.0)), ext?);
        (w != 0.0 && h != 0.0).then_some([org.0, org.1, org.0 + w, org.1 + h])
    }

    /// Logical units to the inch.
    pub fn inch(&self) -> f64 {
        match self.placeable {
            Some((_, inch)) if inch > 0 => f64::from(inch),
            _ => 96.0,
        }
    }

    /// The size at 96 dpi.
    pub fn natural(&self, b: &[u8]) -> Option<(f64, f64)> {
        let f = self.frame(b)?;
        let scale = if self.placeable.is_some() {
            96.0 / self.inch()
        } else {
            1.0
        };
        Some(((f[2] - f[0]).abs() * scale, (f[3] - f[1]).abs() * scale))
    }
}

pub(crate) fn play(bytes: &[u8], header: &Header, p: &mut Player<'_>) -> Result<(), Error> {
    for (count, (function, d)) in records(bytes, header.records).enumerate() {
        if count > MAX_RECORDS {
            return Err(Error::TooLarge);
        }
        let _ = record(p, function, d);
        if p.over_budget {
            return Err(Error::TooLarge);
        }
    }
    Ok(())
}

fn w(d: &[u8], i: usize) -> Option<i32> {
    i16le(d, i * 2).map(i32::from)
}

fn wu(d: &[u8], i: usize) -> Option<u32> {
    u16le(d, i * 2).map(u32::from)
}

fn rop(d: &[u8], i: usize) -> Option<u32> {
    Some(wu(d, i)? | (wu(d, i + 1)? << 16))
}

fn xy_points(d: &[u8], at: usize, n: usize) -> Option<Vec<P>> {
    let s = d.get(at..at.checked_add(n.checked_mul(4)?)?)?;
    Some(
        s.chunks_exact(4)
            .map(|c| {
                (
                    f64::from(i16::from_le_bytes([c[0], c[1]])),
                    f64::from(i16::from_le_bytes([c[2], c[3]])),
                )
            })
            .collect(),
    )
}

/// The region object of `META_CREATEREGION`.
fn region(d: &[u8]) -> Option<Vec<[i32; 4]>> {
    let scans = u16le(d, 10)? as usize;
    let mut at = 22;
    let mut rects = Vec::new();
    for _ in 0..scans {
        let count = u16le(d, at)? as usize;
        let (top, bottom) = (i32::from(i16le(d, at + 2)?), i32::from(i16le(d, at + 4)?));
        let line = d.get(at + 6..at.checked_add(6 + count * 2)?)?;
        for pair in line.chunks_exact(4) {
            let l = i32::from(i16::from_le_bytes([pair[0], pair[1]]));
            let r = i32::from(i16::from_le_bytes([pair[2], pair[3]]));
            rects.push([l, top, r, bottom]);
        }
        at += 6 + count * 2 + 2;
    }
    Some(rects)
}

fn string_at(d: &[u8], at: usize, n: usize) -> Option<String> {
    Some(latin1(d.get(at..at.checked_add(n)?)?))
}

fn selected_region(p: &Player<'_>, index: u32) -> Option<Rc<Vec<[i32; 4]>>> {
    match p.object(index as usize)? {
        Object::Region(r) => Some(r.clone()),
        _ => None,
    }
}

fn pen(d: &[u8]) -> Option<Pen> {
    Some(Pen {
        style: wu(d, 0)? & 0xFF,
        width: f64::from(w(d, 1)?),
        color: colorref(d, 6)?,
        cosmetic: false,
        cap: Cap::Round,
        join: Join::Round,
        dashes: Rc::default(),
    })
}

fn brush(d: &[u8]) -> Option<Brush> {
    let color = colorref(d, 2)?;
    Some(match wu(d, 0)? {
        1 => Brush::Null,
        2 => Brush::Hatch {
            style: wu(d, 3)?,
            color,
        },
        _ => Brush::Solid(color),
    })
}

fn font(d: &[u8]) -> Option<FontSpec> {
    // the name runs to the end of a short record, at most 32 bytes
    let face = d.get(18..)?;
    let face = &face[..face.len().min(32)];
    let end = face.iter().position(|&b| b == 0).unwrap_or(face.len());
    Some(FontSpec {
        height: w(d, 0)?,
        escapement: w(d, 2)?,
        weight: wu(d, 4)?.min(1000) as u16,
        italic: *d.get(10)? != 0,
        underline: *d.get(11)? != 0,
        strikeout: *d.get(12)? != 0,
        face: latin1(&face[..end]),
    })
}

fn record(p: &mut Player<'_>, function: u16, d: &[u8]) -> Option<()> {
    match function {
        0x001E => p.save(),
        0x0127 => p.restore(w(d, 0)?),
        0x0102 => p.dc.opaque_bk = wu(d, 0)? == 2,
        0x0103 => p.set_map_mode(wu(d, 0)?),
        0x0104 => p.dc.rop2 = wu(d, 0)?,
        0x0106 => p.dc.winding = wu(d, 0)? == 2,
        0x0107 => p.dc.stretch_mode = wu(d, 0)?,
        0x012E => p.dc.text_align = wu(d, 0)?,
        0x0201 => p.set_bk_color(colorref(d, 0)?),
        0x0209 => p.set_text_color(colorref(d, 0)?),
        0x020B => p.set_window_org(w(d, 1)?, w(d, 0)?),
        0x020C => p.set_window_ext(w(d, 1)?, w(d, 0)?),
        0x020D => p.set_viewport_org(w(d, 1)?, w(d, 0)?),
        0x020E => p.set_viewport_ext(w(d, 1)?, w(d, 0)?),
        0x020F => p.offset_window_org(w(d, 1)?, w(d, 0)?),
        0x0211 => p.offset_viewport_org(w(d, 1)?, w(d, 0)?),
        0x0410 => p.scale_window_ext(w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?),
        0x0412 => p.scale_viewport_ext(w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?),
        0x0213 => p.line_to(w(d, 1)?, w(d, 0)?),
        0x0214 => p.move_to(w(d, 1)?, w(d, 0)?),
        0x0415 => p.exclude_clip_rect([w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?]),
        0x0416 => p.intersect_clip_rect([w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?]),
        0x0220 => p.offset_clip(w(d, 1)?, w(d, 0)?),
        0x0817 | 0x081A | 0x0830 => {
            let b = [w(d, 7)?, w(d, 6)?, w(d, 5)?, w(d, 4)?];
            let s = (f64::from(w(d, 3)?), f64::from(w(d, 2)?));
            let e = (f64::from(w(d, 1)?), f64::from(w(d, 0)?));
            let kind = match function {
                0x0817 => 0,
                0x0830 => 1,
                _ => 2,
            };
            p.arc(kind, b, s, e);
        }
        0x0418 => p.ellipse(w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?),
        0x041B => p.rectangle(w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?),
        0x061C => p.round_rect(w(d, 5)?, w(d, 4)?, w(d, 3)?, w(d, 2)?, w(d, 1)?, w(d, 0)?),
        0x0324 | 0x0325 => {
            let n = wu(d, 0)? as usize;
            let pts = xy_points(d, 2, n)?;
            if function == 0x0324 {
                p.polygon(&pts);
            } else {
                p.polyline(&pts, false);
            }
        }
        0x0538 => {
            let n = wu(d, 0)? as usize;
            let counts: Vec<usize> = (0..n)
                .map(|i| wu(d, 1 + i).map(|v| v as usize))
                .collect::<Option<_>>()?;
            let mut at = 2 + n * 2;
            let mut rings = Vec::new();
            for c in counts {
                rings.push(xy_points(d, at, c)?);
                at += c * 4;
            }
            p.poly_polygon(&rings);
        }
        0x041F => {
            let color = colorref(d, 0)?;
            p.set_pixel(w(d, 3)?, w(d, 2)?, color);
        }
        0x0521 => {
            let n = wu(d, 0)? as usize;
            let text = string_at(d, 2, n)?;
            let at = 2 + n + n % 2;
            let (y, x) = (i32::from(i16le(d, at)?), i32::from(i16le(d, at + 2)?));
            p.text_out(x, y, &text, None, 0, None);
        }
        0x0A32 => {
            let (y, x, n, opts) = (w(d, 0)?, w(d, 1)?, wu(d, 2)? as usize, wu(d, 3)?);
            let (rect, at) = if opts & 6 != 0 {
                (Some([w(d, 4)?, w(d, 5)?, w(d, 6)?, w(d, 7)?]), 16)
            } else {
                (None, 8)
            };
            let text = string_at(d, at, n)?;
            let dx_at = at + n + n % 2;
            let count = text.chars().count();
            let dx: Option<Vec<i32>> = (d.len() >= dx_at + count * 2 && count > 0).then(|| {
                (0..count)
                    .map(|i| i32::from(i16le(d, dx_at + i * 2).unwrap_or(0)))
                    .collect()
            });
            p.text_out(x, y, &text, dx.as_deref(), opts, rect);
        }
        // a create record takes its slot even when its body cannot be read
        0x02FA => p.create_next(pen(d).map_or(Object::Other, Object::Pen)),
        0x02FC => p.create_next(brush(d).map_or(Object::Other, Object::Brush)),
        0x02FB => p.create_next(font(d).map_or(Object::Other, Object::Font)),
        0x06FF => {
            let rects = region(d).unwrap_or_default();
            p.create_next(Object::Region(Rc::new(rects)));
        }
        0x0142 => {
            // every style but BS_PATTERN, whose Bitmap16 is not read, holds a DIB
            let object = match wu(d, 0)? {
                3 => Object::Brush(Brush::Solid([128, 128, 128, 255])),
                _ => match d.get(4..).and_then(|b| dib_packed(p, b)) {
                    Some((img, _)) => Object::Brush(Brush::Pattern(Rc::new(img))),
                    None => Object::Other,
                },
            };
            p.create_next(object);
        }
        0x01F9 | 0x00F7 | 0x02FD | 0x06FE => p.create_next(Object::Other),
        0x01F0 => p.delete_object(wu(d, 0)? as usize),
        0x012D => p.select(wu(d, 0)? as usize),
        0x0F43 => {
            let (rop, sh, sw, sy, sx) = (rop(d, 0)?, w(d, 3)?, w(d, 4)?, w(d, 5)?, w(d, 6)?);
            let (dh, dw, dy, dx) = (w(d, 7)?, w(d, 8)?, w(d, 9)?, w(d, 10)?);
            let (img, bottom_up) = dib_packed(p, d.get(22..)?)?;
            let sy = if bottom_up {
                img.height as i32 - sy - sh.abs()
            } else {
                sy
            };
            p.draw_bitmap(
                &img,
                [sx, sy, sw, sh],
                [dx, dy, dw, dh],
                rop,
                Alpha::Ignore,
                None,
            );
        }
        0x0B41 => {
            let (rop, sh, sw, sy, sx) = (rop(d, 0)?, w(d, 2)?, w(d, 3)?, w(d, 4)?, w(d, 5)?);
            // without a bitmap a reserved word comes before the destination
            let (at, first) = if d.len() <= 22 {
                (usize::MAX, 7)
            } else {
                (20, 6)
            };
            let (dh, dw, dy, dx) = (
                w(d, first)?,
                w(d, first + 1)?,
                w(d, first + 2)?,
                w(d, first + 3)?,
            );
            blit(p, d, at, rop, [sx, sy, sw, sh], [dx, dy, dw, dh]);
        }
        0x0940 => {
            let rop = rop(d, 0)?;
            if d.len() <= 18 {
                let (h, wd, dy, dx) = (w(d, 5)?, w(d, 6)?, w(d, 7)?, w(d, 8)?);
                blit(p, d, usize::MAX, rop, [0, 0, wd, h], [dx, dy, wd, h]);
            } else {
                let (sy, sx, h, wd, dy, dx) =
                    (w(d, 2)?, w(d, 3)?, w(d, 4)?, w(d, 5)?, w(d, 6)?, w(d, 7)?);
                blit(p, d, 16, rop, [sx, sy, wd, h], [dx, dy, wd, h]);
            }
        }
        0x0D33 => {
            let (sy, sx, h, wd, dy, dx) =
                (w(d, 3)?, w(d, 4)?, w(d, 5)?, w(d, 6)?, w(d, 7)?, w(d, 8)?);
            let (img, bottom_up) = dib_packed(p, d.get(18..)?)?;
            let sy = if bottom_up {
                img.height as i32 - sy - h.abs()
            } else {
                sy
            };
            p.draw_bitmap(
                &img,
                [sx, sy, wd, h],
                [dx, dy, wd, h],
                0x00CC_0020,
                Alpha::Ignore,
                None,
            );
        }
        0x061D => {
            let (rop, h, wd, y, x) = (rop(d, 0)?, w(d, 2)?, w(d, 3)?, w(d, 4)?, w(d, 5)?);
            let empty = Image {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            };
            p.draw_bitmap(
                &empty,
                [0, 0, 0, 0],
                [x, y, wd, h],
                rop,
                Alpha::Ignore,
                None,
            );
        }
        0x0228 => {
            let rects = selected_region(p, wu(d, 0)?)?;
            let brush = p.brush_of(wu(d, 1)? as usize);
            p.fill_region(&rects, brush);
        }
        0x0429 => {
            let rects = selected_region(p, wu(d, 0)?)?;
            let brush = p.brush_of(wu(d, 1)? as usize)?;
            p.frame_region(&rects, brush, w(d, 3)?, w(d, 2)?);
        }
        0x012B => {
            let rects = selected_region(p, wu(d, 0)?)?;
            let brush = p.dc.brush.clone();
            p.fill_region(&rects, Some(brush));
        }
        0x012C => {
            let rects = selected_region(p, wu(d, 0)?);
            p.select_clip_region(5, rects.as_ref());
        }
        _ => {}
    }
    Some(())
}

/// A DIB blit whose bitmap starts at byte `at` of the record, or the pattern operation alone when
/// there is none.
fn blit(p: &mut Player<'_>, d: &[u8], at: usize, rop: u32, src: [i32; 4], dest: [i32; 4]) {
    let dib = d
        .get(at..)
        .filter(|s| s.len() > 12)
        .and_then(|s| dib_packed(p, s));
    match dib {
        Some((img, bottom_up)) => {
            let mut src = src;
            if bottom_up {
                src[1] = img.height as i32 - src[1] - src[3].abs();
            }
            p.draw_bitmap(&img, src, dest, rop, Alpha::Ignore, None);
        }
        None => {
            let empty = Image {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            };
            p.draw_bitmap(&empty, [0, 0, 0, 0], dest, rop, Alpha::Ignore, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_name_ends_with_a_short_record() {
        let mut d = [0u8; 18].to_vec();
        d.extend_from_slice(b"Arial");
        assert_eq!(font(&d).unwrap().face, "Arial");
        d.truncate(17);
        assert!(font(&d).is_none());
    }
}
