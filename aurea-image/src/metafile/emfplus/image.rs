//! EMF+ image objects and the draw calls that place them.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use super::super::play_depth;
use super::super::player::Player;
use super::super::raster::RasterTarget;
use super::super::read::{f32le, i32le, u16le, u32le};
use super::super::target::Point;
use super::path::{P, read_points};
use super::{Plus, read_rect};
use crate::{Error, Format, Image, Limits, decode, sniff};
use alloc::vec::Vec;
use aurea_raster::math::double as m;

/// Nested metafiles may hold metafiles only this deep.
const MAX_DEPTH: u8 = 3;
/// Longest side a nested metafile is drawn at.
const NESTED_SIDE: f64 = 2048.0;

pub(super) enum Img {
    Bitmap(Image),
    /// A whole WMF or EMF file.
    Meta(Vec<u8>),
}

pub(super) fn parse(d: &[u8], limits: &Limits) -> Option<Img> {
    match u32le(d, 4)? {
        1 => parse_bitmap(d, limits).map(Img::Bitmap),
        2 => {
            let size = u32le(d, 12)? as usize;
            Some(Img::Meta(d.get(16..16usize.checked_add(size)?)?.to_vec()))
        }
        _ => None,
    }
}

/// An `EmfPlusImage` that holds a bitmap, as pixels or as a compressed file.
pub(super) fn parse_bitmap(d: &[u8], limits: &Limits) -> Option<Image> {
    if u32le(d, 4)? != 1 {
        return None;
    }
    let (w, h) = (i32le(d, 8)?, i32le(d, 12)?);
    let stride = i32le(d, 16)?;
    let (format, kind) = (u32le(d, 20)?, u32le(d, 24)?);
    let body = d.get(28..)?;
    if kind == 1 {
        // a metafile here would play without the depth count of the metafile kind
        if matches!(sniff(body), Some(Format::Emf | Format::Wmf)) {
            return None;
        }
        return decode(body, limits).ok();
    }
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    let len = limits.rgba_len(w, h).ok()?;
    let bpp = ((format >> 8) & 0xFF) as usize;
    let (palette, data) = if format & 0x0001_0000 != 0 {
        let n = u32le(body, 4)? as usize;
        let table = body.get(8..8usize.checked_add(n.checked_mul(4)?)?)?;
        (table, body.get(8 + n * 4..)?)
    } else {
        (&[][..], body)
    };
    let row = (w as usize).checked_mul(bpp)?.div_ceil(8);
    let stride = if stride > 0 {
        stride as usize
    } else {
        row.next_multiple_of(4)
    };
    if stride < row {
        return None;
    }
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).ok()?;
    for y in 0..h as usize {
        let line = data.get(y.checked_mul(stride)?..)?.get(..row)?;
        for x in 0..w as usize {
            pixels.extend_from_slice(&pixel(format, palette, line, x)?);
        }
    }
    Some(Image {
        width: w,
        height: h,
        pixels,
    })
}

fn pixel(format: u32, palette: &[u8], line: &[u8], x: usize) -> Option<[u8; 4]> {
    let expand = |v: u16, bits: u32| {
        let v = u32::from(v);
        ((v << (8 - bits)) | (v >> (2 * bits - 8))) as u8
    };
    let bpp = (format >> 8) & 0xFF;
    if format & 0x0001_0000 != 0 {
        let index = match bpp {
            1 => usize::from((line.get(x / 8)? >> (7 - x % 8)) & 1),
            4 => usize::from((line.get(x / 2)? >> (4 * (1 - x % 2))) & 15),
            8 => usize::from(*line.get(x)?),
            _ => return None,
        };
        let e = palette.get(index * 4..index * 4 + 4);
        return Some(e.map_or([0; 4], |e| [e[2], e[1], e[0], e[3]]));
    }
    Some(match (format & 0xFF, bpp) {
        (5, 16) => {
            let v = u16le(line, x * 2)?;
            [
                expand((v >> 10) & 31, 5),
                expand((v >> 5) & 31, 5),
                expand(v & 31, 5),
                255,
            ]
        }
        (6, 16) => {
            let v = u16le(line, x * 2)?;
            [
                expand((v >> 11) & 31, 5),
                expand((v >> 5) & 63, 6),
                expand(v & 31, 5),
                255,
            ]
        }
        (7, 16) => {
            let v = u16le(line, x * 2)?;
            [
                expand((v >> 10) & 31, 5),
                expand((v >> 5) & 31, 5),
                expand(v & 31, 5),
                if v & 0x8000 != 0 { 255 } else { 0 },
            ]
        }
        (8, 24) => {
            let b = line.get(x * 3..x * 3 + 3)?;
            [b[2], b[1], b[0], 255]
        }
        (9, 32) => {
            let b = line.get(x * 4..x * 4 + 4)?;
            [b[2], b[1], b[0], 255]
        }
        (10, 32) => {
            let b = line.get(x * 4..x * 4 + 4)?;
            [b[2], b[1], b[0], b[3]]
        }
        (11, 32) => {
            let b = line.get(x * 4..x * 4 + 4)?;
            let a = u32::from(b[3]);
            let un =
                |c: u8| ((u32::from(c) * 255 + a / 2).checked_div(a).unwrap_or(0)).min(255) as u8;
            [un(b[2]), un(b[1]), un(b[0]), b[3]]
        }
        _ => return None,
    })
}

impl Plus {
    /// `DrawImage`: the source rectangle of the image into a destination rectangle.
    pub(super) fn draw_image(&self, p: &mut Player<'_>, flags: u16, d: &[u8]) -> Option<()> {
        let src = [
            f64::from(f32le(d, 8)?),
            f64::from(f32le(d, 12)?),
            f64::from(f32le(d, 16)?),
            f64::from(f32le(d, 20)?),
        ];
        let mut at = 24;
        let [x, y, w, h] = read_rect(d, &mut at, flags & 0x4000 != 0)?;
        let img = self.image_obj(u32::from(flags & 0xFF))?;
        self.put_image(p, &img, src, [(x, y), (x + w, y), (x, y + h)]);
        Some(())
    }

    /// `DrawImagePoints`: the source rectangle onto a parallelogram of three corners.
    pub(super) fn draw_image_points(&self, p: &mut Player<'_>, flags: u16, d: &[u8]) -> Option<()> {
        let src = [
            f64::from(f32le(d, 8)?),
            f64::from(f32le(d, 12)?),
            f64::from(f32le(d, 16)?),
            f64::from(f32le(d, 20)?),
        ];
        if u32le(d, 24)? != 3 {
            return None;
        }
        let mut at = 28;
        let pts = read_points(d, &mut at, 3, flags)?;
        let img = self.image_obj(u32::from(flags & 0xFF))?;
        self.put_image(p, &img, src, [pts[0], pts[1], pts[2]]);
        Some(())
    }

    fn put_image(&self, p: &mut Player<'_>, img: &Img, src: [f64; 4], q: [P; 3]) {
        let pts = q.map(|(x, y)| p.pt(x, y));
        let dist = |a: Point, b: Point| m::hypot(f64::from(b.x - a.x), f64::from(b.y - a.y));
        let (dw, dh) = (dist(pts[0], pts[1]), dist(pts[0], pts[2]));
        match img {
            Img::Bitmap(im) => {
                let clamp = |v: f64, hi: u32| v.clamp(0.0, f64::from(hi)) as u32;
                let (x0, y0) = (
                    clamp(m::floor(src[0]), im.width),
                    clamp(m::floor(src[1]), im.height),
                );
                let (x1, y1) = (
                    clamp(m::ceil(src[0] + src[2]), im.width),
                    clamp(m::ceil(src[1] + src[3]), im.height),
                );
                if x1 <= x0 || y1 <= y0 || !p.spend((x1 - x0) as usize * (y1 - y0) as usize / 16) {
                    return;
                }
                let (cw, ch) = (x1 - x0, y1 - y0);
                let crop;
                let shown = if (x0, y0, x1, y1) == (0, 0, im.width, im.height) {
                    im
                } else {
                    let mut pixels = Vec::with_capacity(cw as usize * ch as usize * 4);
                    for y in y0..y1 {
                        let at = (y as usize * im.width as usize + x0 as usize) * 4;
                        pixels.extend_from_slice(&im.pixels[at..at + cw as usize * 4]);
                    }
                    crop = Image {
                        width: cw,
                        height: ch,
                        pixels,
                    };
                    &crop
                };
                let same = |a: f64, b: u32| (a - f64::from(b)).abs() < 0.01 * f64::from(b);
                let smooth = !self.nearest && !(same(dw, cw) && same(dh, ch));
                p.sync_clip();
                p.image_target(shown, pts, smooth);
            }
            Img::Meta(bytes) => {
                if self.depth >= MAX_DEPTH || !(dw >= 1.0 && dh >= 1.0) {
                    return;
                }
                let k = (NESTED_SIDE / dw.max(dh)).min(1.0);
                let (w, h) = (
                    m::round(dw * k).max(1.0) as u32,
                    m::round(dh * k).max(1.0) as u32,
                );
                // the nested file draws from what is left of this one's work
                if !p.spend_work(u64::from(w) * u64::from(h)) {
                    return;
                }
                let Ok(mut t) = RasterTarget::new((w, h), &p.limits) else {
                    return;
                };
                let before = p.work_left();
                let mut limits = Limits {
                    max_work: before,
                    ..p.limits
                };
                let played = play_depth(bytes, &mut t, (w, h), &mut limits, self.depth + 1);
                p.over_budget |= played == Err(Error::TooLarge);
                if !p.spend_work(before - limits.max_work) || played.is_err() {
                    return;
                }
                let Ok(image) = t.into_image() else {
                    return;
                };
                p.sync_clip();
                p.image_target(&image, pts, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode_png;
    use alloc::vec;

    /// An `EmfPlusImage` of a bitmap whose data is the compressed file `body`.
    fn compressed(body: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 28];
        (d[4], d[24]) = (1, 1);
        d.extend_from_slice(body);
        d
    }

    #[test]
    fn a_compressed_bitmap_may_be_a_picture_but_not_a_metafile() {
        let png = encode_png(&Image {
            width: 1,
            height: 1,
            pixels: vec![1, 2, 3, 255],
        })
        .unwrap();
        assert!(parse_bitmap(&compressed(&png), &Limits::default()).is_some());
        let mut emf = vec![0u8; 88];
        (emf[0], emf[4]) = (1, 88);
        emf[40..44].copy_from_slice(b" EMF");
        assert_eq!(sniff(&emf), Some(Format::Emf));
        assert!(parse_bitmap(&compressed(&emf), &Limits::default()).is_none());
    }
}
