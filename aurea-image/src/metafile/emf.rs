//! Enhanced Metafile records ([MS-EMF]) played onto the GDI machine.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::cognitive_complexity,
    clippy::too_many_lines
)]

use super::draw::{Alpha, dib_image, latin1, utf16};
use super::emfplus::Plus;
use super::player::{P, Player};
use super::read::{colorref, f32le, i32le, points16, points32, u16le, u32le};
use super::state::{Brush, FontSpec, Object, Pen, Xform};
use super::target::{Cap, Join};
use crate::{Error, Image};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

/// Records past this are a hostile or broken file.
const MAX_RECORDS: usize = 1 << 22;

const SIGNATURE: u32 = 0x464D_4520;

/// What the `EMR_HEADER` says about the picture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    pub bounds: [i32; 4],
    /// The picture frame in 0.01 mm.
    pub frame: [i32; 4],
    pub device: (i32, i32),
    pub millimeters: (i32, i32),
    /// `szlMicrometers`, present in headers of 100 bytes or more; zero when absent.
    pub micrometers: (i32, i32),
}

pub(crate) fn header(b: &[u8]) -> Option<Header> {
    if u32le(b, 0)? != 1 || u32le(b, 40)? != SIGNATURE || u32le(b, 4)? < 88 {
        return None;
    }
    let rect = |at| {
        Some([
            i32le(b, at)?,
            i32le(b, at + 4)?,
            i32le(b, at + 8)?,
            i32le(b, at + 12)?,
        ])
    };
    Some(Header {
        bounds: rect(8)?,
        frame: rect(24)?,
        device: (i32le(b, 72)?, i32le(b, 76)?),
        millimeters: (i32le(b, 80)?, i32le(b, 84)?),
        micrometers: if u32le(b, 4)? >= 108 {
            (i32le(b, 100)?, i32le(b, 104)?)
        } else {
            (0, 0)
        },
    })
}

impl Header {
    /// Device pixels to the millimetre, across and down.
    pub fn ppmm(&self) -> (f64, f64) {
        let one = |px: i32, mm: i32, um: i32| {
            if px > 0 && um > 0 {
                f64::from(px) / f64::from(um) * 1000.0
            } else if px > 0 && mm > 0 {
                f64::from(px) / f64::from(mm)
            } else {
                96.0 / 25.4
            }
        };
        (
            one(self.device.0, self.millimeters.0, self.micrometers.0),
            one(self.device.1, self.millimeters.1, self.micrometers.1),
        )
    }

    /// The picture frame in device units: from the frame, else the bounds, else the device.
    pub fn frame_device(&self) -> [f64; 4] {
        let (px, py) = self.ppmm();
        let f = self.frame.map(f64::from);
        if f[2] > f[0] && f[3] > f[1] {
            return [
                f[0] / 100.0 * px,
                f[1] / 100.0 * py,
                f[2] / 100.0 * px,
                f[3] / 100.0 * py,
            ];
        }
        let b = self.bounds.map(f64::from);
        if b[2] >= b[0] && b[3] >= b[1] {
            return [b[0], b[1], b[2] + 1.0, b[3] + 1.0];
        }
        [
            0.0,
            0.0,
            f64::from(self.device.0.max(1)),
            f64::from(self.device.1.max(1)),
        ]
    }

    /// The frame in reference-device pixels, the size the picture was drawn at.
    pub fn natural(&self) -> (f64, f64) {
        let f = self.frame_device();
        (f[2] - f[0], f[3] - f[1])
    }
}

/// Plays every record after the header.
pub(crate) fn play(bytes: &[u8], p: &mut Player<'_>, depth: u8) -> Result<(), Error> {
    let mut plus = Plus::new(depth);
    let mut at = 0usize;
    let mut count = 0usize;
    while at + 8 <= bytes.len() {
        let (Some(ty), Some(size)) = (u32le(bytes, at), u32le(bytes, at + 4)) else {
            break;
        };
        let size = size as usize;
        if size < 8 || !size.is_multiple_of(4) || at + size > bytes.len() {
            break;
        }
        count += 1;
        if count > MAX_RECORDS {
            return Err(Error::TooLarge);
        }
        if ty == 14 {
            break;
        }
        let body = &bytes[at..at + size];
        if !(ty == 70 && plus.comment(p, body)) && ty != 1 && !plus.gdi_blocked() {
            let _ = record(p, ty, body);
        }
        if p.over_budget {
            return Err(Error::TooLarge);
        }
        at += size;
    }
    Ok(())
}

/// `n` points at `at` as 32-bit pairs, or 16-bit when `small`.
fn points(r: &[u8], at: usize, n: usize, small: bool) -> Option<Vec<P>> {
    if small {
        points16(r, at, n)
    } else {
        points32(r, at, n)
    }
}

fn rect(r: &[u8], at: usize) -> Option<[i32; 4]> {
    Some([
        i32le(r, at)?,
        i32le(r, at + 4)?,
        i32le(r, at + 8)?,
        i32le(r, at + 12)?,
    ])
}

fn count_at(r: &[u8], at: usize) -> Option<usize> {
    let n = u32le(r, at)? as usize;
    (n <= r.len()).then_some(n)
}

fn part(r: &[u8], off: u32, len: u32) -> Option<&[u8]> {
    let (off, len) = (off as usize, len as usize);
    r.get(off..off.checked_add(len)?)
}

/// The DIB a record points at with the four offset and size fields starting at `at`.
fn dib_at(p: &mut Player<'_>, r: &[u8], at: usize) -> Option<(Image, bool)> {
    let bmi = part(r, u32le(r, at)?, u32le(r, at + 4)?)?;
    let bits = part(r, u32le(r, at + 8)?, u32le(r, at + 12)?)?;
    dib_image(p, bmi, bits)
}

fn xform(r: &[u8], at: usize) -> Option<Xform> {
    Some(Xform {
        a: f64::from(f32le(r, at)?),
        b: f64::from(f32le(r, at + 4)?),
        c: f64::from(f32le(r, at + 8)?),
        d: f64::from(f32le(r, at + 12)?),
        e: f64::from(f32le(r, at + 16)?),
        f: f64::from(f32le(r, at + 20)?),
    })
}

/// A region's rectangles from an `RGNDATA`.
fn region(r: &[u8], at: usize, len: usize) -> Option<Vec<[i32; 4]>> {
    let data = r.get(at..at.checked_add(len)?)?;
    let hdr = u32le(data, 0)? as usize;
    let n = u32le(data, 8)? as usize;
    let body = data.get(hdr..)?;
    if n > body.len() / 16 {
        return None;
    }
    (0..n).map(|i| rect(body, i * 16)).collect()
}

fn brush_of(style: u32, color: [u8; 4], hatch: u32) -> Brush {
    match style {
        0 => Brush::Solid(color),
        2 => Brush::Hatch {
            style: hatch,
            color,
        },
        1 => Brush::Null,
        _ => Brush::Solid(color),
    }
}

fn utf16_at(r: &[u8], off: usize, n: usize) -> Option<String> {
    let s = r.get(off..off.checked_add(n.checked_mul(2)?)?)?;
    Some(utf16(
        s.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])),
    ))
}

fn face_name(r: &[u8], at: usize) -> Option<String> {
    let s = r.get(at..at.checked_add(64)?)?;
    let units = s
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0);
    Some(utf16(units))
}

fn text_record(p: &mut Player<'_>, r: &[u8], wide: bool) -> Option<()> {
    let (x, y) = (i32le(r, 36)?, i32le(r, 40)?);
    let n = count_at(r, 44)?;
    let off = u32le(r, 48)? as usize;
    let options = u32le(r, 52)?;
    let rc = rect(r, 56)?;
    let off_dx = u32le(r, 72)? as usize;
    let text = if wide {
        utf16_at(r, off, n)?
    } else {
        latin1(r.get(off..off.checked_add(n)?)?)
    };
    let per = if options & 0x2000 != 0 { 2 } else { 1 };
    let dx: Option<Vec<i32>> = if off_dx != 0 {
        let end = off_dx.checked_add(n.checked_mul(4 * per)?)?;
        let d = r.get(off_dx..end)?;
        Some(
            d.chunks_exact(4 * per)
                .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect(),
        )
    } else {
        None
    };
    let has_rect = options & 6 != 0;
    p.text_out(x, y, &text, dx.as_deref(), options, has_rect.then_some(rc));
    Some(())
}

fn small_text(p: &mut Player<'_>, r: &[u8]) -> Option<()> {
    let (x, y) = (i32le(r, 8)?, i32le(r, 12)?);
    let n = count_at(r, 16)?;
    let options = u32le(r, 20)?;
    // ETO_NO_RECT leaves the bounds rectangle out; ETO_SMALL_CHARS (0x200) makes the text bytes
    let at: usize = if options & 0x100 != 0 { 36 } else { 52 };
    let text = if options & 0x200 != 0 {
        latin1(r.get(at..at.checked_add(n)?)?)
    } else {
        utf16_at(r, at, n)?
    };
    p.text_out(x, y, &text, None, 0, None);
    Some(())
}

fn pen_style(p: &mut Player<'_>, style: u32, width: f64, color: [u8; 4], ext: bool) -> Pen {
    let _ = p;
    let kind = style & 0xFF;
    let geometric = !ext || style & 0xF_0000 == 0x1_0000;
    Pen {
        style: kind,
        width,
        color,
        cosmetic: !geometric,
        cap: match style & 0xF00 {
            0x100 => Cap::Square,
            0x200 => Cap::Butt,
            _ => Cap::Round,
        },
        join: match style & 0xF000 {
            0x1000 => Join::Bevel,
            0x2000 => Join::Miter,
            _ => Join::Round,
        },
        dashes: Rc::default(),
    }
}

fn record(p: &mut Player<'_>, ty: u32, r: &[u8]) -> Option<()> {
    let i = |at: usize| i32le(r, at);
    match ty {
        // polygons, polylines and beziers, 32-bit then 16-bit points
        2 | 3 | 4 | 5 | 6 | 85..=89 => {
            let small = ty >= 85;
            let kind = if small { ty - 83 } else { ty };
            let pts = points(r, 28, count_at(r, 24)?, small)?;
            match kind {
                2 => p.poly_bezier(&pts, false),
                3 => p.polygon(&pts),
                4 => p.polyline(&pts, false),
                5 => p.poly_bezier(&pts, true),
                _ => p.polyline(&pts, true),
            }
        }
        7 | 8 | 90 | 91 => {
            let small = ty >= 90;
            let polys = count_at(r, 24)?;
            let total = count_at(r, 28)?;
            let counts = r.get(32..32usize.checked_add(polys.checked_mul(4)?)?)?;
            let pts = points(r, 32 + polys * 4, total, small)?;
            let mut rings = Vec::new();
            let mut next = 0usize;
            for c in counts.chunks_exact(4) {
                let n = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize;
                let end = next.checked_add(n).filter(|&e| e <= pts.len())?;
                rings.push(pts[next..end].to_vec());
                next = end;
            }
            if ty == 8 || ty == 91 {
                p.poly_polygon(&rings);
            } else {
                p.poly_polyline(&rings);
            }
        }
        56 | 92 => {
            let n = count_at(r, 24)?;
            let small = ty == 92;
            let pts = points(r, 28, n, small)?;
            let at = 28 + n * if small { 4 } else { 8 };
            let types = r.get(at..at.checked_add(n)?)?;
            p.poly_draw(&pts, types);
        }
        9 => p.set_window_ext(i(8)?, i(12)?),
        10 => p.set_window_org(i(8)?, i(12)?),
        11 => p.set_viewport_ext(i(8)?, i(12)?),
        12 => p.set_viewport_org(i(8)?, i(12)?),
        13 => p.dc.brush_org = (f64::from(i(8)?), f64::from(i(12)?)),
        15 => p.set_pixel(i(8)?, i(12)?, colorref(r, 16)?),
        17 => p.set_map_mode(u32le(r, 8)?),
        18 => p.dc.opaque_bk = u32le(r, 8)? == 2,
        19 => p.dc.winding = u32le(r, 8)? == 2,
        20 => p.dc.rop2 = u32le(r, 8)?,
        21 => p.dc.stretch_mode = u32le(r, 8)?,
        22 => p.dc.text_align = u32le(r, 8)?,
        24 => p.set_text_color(colorref(r, 8)?),
        25 => p.set_bk_color(colorref(r, 8)?),
        26 => p.offset_clip(i(8)?, i(12)?),
        27 => p.move_to(i(8)?, i(12)?),
        28 => {}
        29 => p.exclude_clip_rect(rect(r, 8)?),
        30 => p.intersect_clip_rect(rect(r, 8)?),
        31 => p.scale_viewport_ext(i(8)?, i(12)?, i(16)?, i(20)?),
        32 => p.scale_window_ext(i(8)?, i(12)?, i(16)?, i(20)?),
        33 => p.save(),
        34 => p.restore(i(8)?),
        35 => p.set_world(xform(r, 8)?),
        36 => p.modify_world(xform(r, 8)?, u32le(r, 32)?),
        37 => {
            let h = u32le(r, 8)?;
            if h & 0x8000_0000 != 0 {
                p.select_stock(h & 0x7FFF_FFFF);
            } else {
                p.select(h as usize);
            }
        }
        38 => {
            let color = colorref(r, 24)?;
            let pen = pen_style(p, u32le(r, 12)?, f64::from(i(16)?), color, false);
            p.create_at(u32le(r, 8)? as usize, Object::Pen(pen));
        }
        39 => {
            let brush = brush_of(u32le(r, 12)?, colorref(r, 16)?, u32le(r, 20)?);
            p.create_at(u32le(r, 8)? as usize, Object::Brush(brush));
        }
        40 => p.delete_object(u32le(r, 8)? as usize),
        41 => p.angle_arc(i(8)?, i(12)?, u32le(r, 16)?, f32le(r, 20)?, f32le(r, 24)?),
        42 => {
            let b = rect(r, 8)?;
            p.ellipse(b[0], b[1], b[2], b[3]);
        }
        43 => {
            let b = rect(r, 8)?;
            p.rectangle(b[0], b[1], b[2], b[3]);
        }
        44 => {
            let b = rect(r, 8)?;
            p.round_rect(b[0], b[1], b[2], b[3], i(24)?, i(28)?);
        }
        45 | 46 | 47 | 55 => {
            let b = rect(r, 8)?;
            let s = (f64::from(i(24)?), f64::from(i(28)?));
            let e = (f64::from(i(32)?), f64::from(i(36)?));
            let kind = match ty {
                45 => 0,
                46 => 1,
                47 => 2,
                _ => 3,
            };
            p.arc(kind, b, s, e);
        }
        48..=52 | 99..=101 | 122 => {
            if ty == 49 || ty == 99 || ty == 122 {
                p.create_at(u32le(r, 8)? as usize, Object::Other);
            }
        }
        54 => p.line_to(i(8)?, i(12)?),
        57 => p.dc.arc_ccw = u32le(r, 8)? != 2,
        58 => p.dc.miter_limit = f64::from(u32le(r, 8)?),
        59 => p.begin_path(),
        60 => p.end_path(),
        61 => p.close_figure(),
        62 => p.use_path(true, false),
        63 => p.use_path(true, true),
        64 => p.use_path(false, true),
        65 | 66 => {}
        67 => p.select_clip_path(u32le(r, 8)?),
        68 => p.abort_path(),
        // EMF+ rides in comments and is read before this
        70 => {}
        71..=74 => {
            let cb = u32le(r, 24)? as usize;
            let (data_at, brush, frame) = match ty {
                71 => (32, p.brush_of(u32le(r, 28)? as usize), (0, 0)),
                72 => (40, p.brush_of(u32le(r, 28)? as usize), (i(32)?, i(36)?)),
                _ => (28, None, (0, 0)),
            };
            let rects = region(r, data_at, cb)?;
            match ty {
                71 => p.fill_region(&rects, brush),
                72 => p.frame_region(&rects, brush?, frame.0, frame.1),
                _ => {
                    let brush = p.dc.brush.clone();
                    p.fill_region(&rects, Some(brush));
                }
            }
        }
        75 => {
            let cb = u32le(r, 8)? as usize;
            let mode = u32le(r, 12)?;
            if cb == 0 {
                p.select_clip_region(mode, None);
            } else {
                let rects = Rc::new(region(r, 16, cb)?);
                p.select_clip_region(mode, Some(&rects));
            }
        }
        76 | 77 => bit_blt(p, r, ty == 77)?,
        78 => mask_blt(p, r)?,
        80 => {
            let (dx, dy, sx, sy) = (i(24)?, i(28)?, i(32)?, i(36)?);
            let (cx, cy) = (i(40)?, i(44)?);
            let (img, bottom_up) = dib_at(p, r, 48)?;
            let sy = flip_src(sy, cy, img.height, bottom_up);
            p.draw_bitmap(
                &img,
                [sx, sy, cx, cy],
                [dx, dy, cx, cy],
                0x00CC_0020,
                Alpha::Ignore,
                None,
            );
        }
        81 => {
            let (dx, dy, sx, sy) = (i(24)?, i(28)?, i(32)?, i(36)?);
            let (sw, sh) = (i(40)?, i(44)?);
            let rop = u32le(r, 68)?;
            let (dw, dh) = (i(72)?, i(76)?);
            let (img, bottom_up) = dib_at(p, r, 48)?;
            let sy = flip_src(sy, sh, img.height, bottom_up);
            p.draw_bitmap(
                &img,
                [sx, sy, sw, sh],
                [dx, dy, dw, dh],
                rop,
                Alpha::Ignore,
                None,
            );
        }
        82 => {
            let font = FontSpec {
                height: i(12)?,
                escapement: i(20)?,
                weight: u32le(r, 28)?.min(1000) as u16,
                italic: *r.get(32)? != 0,
                underline: *r.get(33)? != 0,
                strikeout: *r.get(34)? != 0,
                face: face_name(r, 40)?,
            };
            p.create_at(u32le(r, 8)? as usize, Object::Font(font));
        }
        83 => text_record(p, r, false)?,
        84 => text_record(p, r, true)?,
        93 | 94 => {
            let (img, _) = dib_at(p, r, 16)?;
            p.create_at(
                u32le(r, 8)? as usize,
                Object::Brush(Brush::Pattern(Rc::new(img))),
            );
        }
        95 => {
            let style = u32le(r, 28)?;
            let width = f64::from(u32le(r, 32)?);
            let brush_style = u32le(r, 36)?;
            let color = colorref(r, 40)?;
            let n = count_at(r, 48)?;
            let mut pen = pen_style(p, style, width, color, true);
            if brush_style == 1 {
                pen.style = 5;
            }
            if style & 0xFF == 7 {
                let d = r.get(52..52usize.checked_add(n.checked_mul(4)?)?)?;
                pen.dashes = d
                    .chunks_exact(4)
                    .map(|c| f64::from(u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
                    .collect();
            }
            p.create_at(u32le(r, 8)? as usize, Object::Pen(pen));
        }
        108 => small_text(p, r)?,
        114 => {
            let (dx, dy, dw, dh) = (i(24)?, i(28)?, i(32)?, i(36)?);
            let (flags, constant, format) = (*r.get(41)?, *r.get(42)?, *r.get(43)?);
            let _ = flags;
            let (sx, sy) = (i(44)?, i(48)?);
            let (sw, sh) = (i(100)?, i(104)?);
            let (img, _) = dib_at(p, r, 84)?;
            let alpha = Alpha::Blend {
                constant,
                per_pixel: format & 1 != 0,
            };
            p.draw_bitmap(
                &img,
                [sx, sy, sw, sh],
                [dx, dy, dw, dh],
                0x00CC_0020,
                alpha,
                None,
            );
        }
        116 => {
            let (dx, dy, dw, dh) = (i(24)?, i(28)?, i(32)?, i(36)?);
            let key = colorref(r, 40)?;
            let (sx, sy) = (i(44)?, i(48)?);
            let (sw, sh) = (i(100)?, i(104)?);
            let (img, _) = dib_at(p, r, 84)?;
            p.draw_bitmap(
                &img,
                [sx, sy, sw, sh],
                [dx, dy, dw, dh],
                0x00CC_0020,
                Alpha::Ignore,
                Some(key),
            );
        }
        118 => {
            let nv = count_at(r, 24)?;
            let nt = count_at(r, 28)?;
            let mode = u32le(r, 32)?;
            let mut verts = Vec::new();
            for k in 0..nv {
                let at = 36 + k * 16;
                let c = |o: usize| u16le(r, at + 8 + o);
                verts.push((i(at)?, i(at + 4)?, [c(0)?, c(2)?, c(4)?, c(6)?]));
            }
            let width = if mode == 2 { 3 } else { 2 };
            let mut items = Vec::new();
            let base = 36 + nv * 16;
            for k in 0..nt {
                let at = base + k * 4 * width;
                let a = u32le(r, at)?;
                let b = u32le(r, at + 4)?;
                let c = if width == 3 { u32le(r, at + 8)? } else { 0 };
                items.push([a, b, c]);
            }
            p.gradient_fill(&verts, &items, mode);
        }
        _ => {}
    }
    Some(())
}

/// The top-down source row for a bottom-up DIB's row `y` of `h` rows.
fn flip_src(y: i32, h: i32, image_h: u32, bottom_up: bool) -> i32 {
    if bottom_up {
        (image_h as i32)
            .saturating_sub(y)
            .saturating_sub(h.saturating_abs())
    } else {
        y
    }
}

fn bit_blt(p: &mut Player<'_>, r: &[u8], stretch: bool) -> Option<()> {
    let (dx, dy, dw, dh) = (i32le(r, 24)?, i32le(r, 28)?, i32le(r, 32)?, i32le(r, 36)?);
    let rop = u32le(r, 40)?;
    let (sx, sy) = (i32le(r, 44)?, i32le(r, 48)?);
    let (sw, sh) = if stretch {
        (i32le(r, 100)?, i32le(r, 104)?)
    } else {
        (dw, dh)
    };
    let have_bitmap = u32le(r, 88).is_some_and(|c| c != 0);
    if !have_bitmap {
        p.draw_bitmap(
            &Image {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            },
            [0, 0, 0, 0],
            [dx, dy, dw, dh],
            rop,
            Alpha::Ignore,
            None,
        );
        return Some(());
    }
    let (img, _) = dib_at(p, r, 84)?;
    p.draw_bitmap(
        &img,
        [sx, sy, sw, sh],
        [dx, dy, dw, dh],
        rop,
        Alpha::Ignore,
        None,
    );
    Some(())
}

fn mask_blt(p: &mut Player<'_>, r: &[u8]) -> Option<()> {
    let (dx, dy, dw, dh) = (i32le(r, 24)?, i32le(r, 28)?, i32le(r, 32)?, i32le(r, 36)?);
    let (sx, sy) = (i32le(r, 44)?, i32le(r, 48)?);
    let (img, _) = dib_at(p, r, 84)?;
    p.draw_bitmap(
        &img,
        [sx, sy, dw, dh],
        [dx, dy, dw, dh],
        0x00CC_0020,
        Alpha::Ignore,
        None,
    );
    Some(())
}

#[cfg(test)]
mod tests {
    use super::flip_src;

    #[test]
    fn extreme_source_heights_do_not_overflow() {
        assert_eq!(flip_src(0, i32::MIN, 10, true), 10 - i32::MAX);
        assert_eq!(flip_src(i32::MIN, i32::MAX, 10, true), 0);
    }
}
