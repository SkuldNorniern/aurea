//! Bitmaps, gradients and text for the player.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::too_many_arguments,
    clippy::cognitive_complexity
)]

use super::player::Player;
use super::state::Brush;
use super::target::{Font, HAlign, Paint, Point, Rgba, TextRun, VAlign};
use crate::Image;
use crate::bmp;
use alloc::string::String;
use alloc::vec::Vec;
use aurea_raster::math::double as m;

/// A DIB cut out of a record: header and palette, then the pixel rows.
pub(crate) fn dib_image(p: &mut Player<'_>, bmi: &[u8], bits: &[u8]) -> Option<(Image, bool)> {
    if !p.spend_work(claimed_pixels(bmi)?) {
        return None;
    }
    let limits = p.limits;
    let size = bmp::u32le(bmi, 0).ok()? as usize;
    let bottom_up = if size == 12 {
        true
    } else {
        (bmp::u32le(bmi, 8).ok()? as i32) > 0
    };
    let mut data = Vec::new();
    data.try_reserve_exact(bmi.len().checked_add(bits.len())?)
        .ok()?;
    data.extend_from_slice(bmi);
    data.extend_from_slice(bits);
    let mut pixels = Vec::new();
    let dib = bmp::decode_dib(&data, Some(bmi.len()), false, &limits, &mut pixels).ok()?;
    Some((
        Image {
            width: dib.width,
            height: dib.height,
            pixels,
        },
        bottom_up,
    ))
}

/// The pixels a DIB header claims, spent from the drawing work before its bitmap is decoded.
fn claimed_pixels(header: &[u8]) -> Option<u64> {
    let (w, h) = if bmp::u32le(header, 0).ok()? == 12 {
        (bmp::u16le(header, 4).ok()?, bmp::u16le(header, 6).ok()?)
    } else {
        let side = |at| Some((bmp::u32le(header, at).ok()? as i32).unsigned_abs());
        (side(4)?, side(8)?)
    };
    Some(u64::from(w) * u64::from(h))
}

/// How a bitmap's alpha is read.
#[derive(Clone, Copy)]
pub(crate) enum Alpha {
    /// The pixels are opaque.
    Ignore,
    /// `AlphaBlend`: a constant alpha, and the premultiplied alpha of the pixels when `per_pixel`.
    Blend { constant: u8, per_pixel: bool },
}

impl Player<'_> {
    /// Draws the `src` part (x, y, width, height in image pixels, sizes signed to mirror) of
    /// `image` into the `dest` rectangle (logical units).
    pub fn draw_bitmap(
        &mut self,
        image: &Image,
        src: [i32; 4],
        dest: [i32; 4],
        rop: u32,
        alpha: Alpha,
        key: Option<Rgba>,
    ) {
        if self.bracket.is_some() || dest[2] == 0 || dest[3] == 0 {
            return;
        }
        let (dl, dt) = (
            f64::from(dest[0].min(dest[0].saturating_add(dest[2]))),
            f64::from(dest[1].min(dest[1].saturating_add(dest[3]))),
        );
        let (dw, dh) = (f64::from(dest[2]).abs(), f64::from(dest[3]).abs());
        match rop {
            0x0000_0042 | 0x00FF_0062 => {
                let c = if rop == 0x42 {
                    [0, 0, 0, 255]
                } else {
                    [255; 4]
                };
                let path = self.rect_path(dl, dt, dl + dw, dt + dh);
                self.sync_clip();
                self.fill_target(&path, &Paint::Solid(c));
                return;
            }
            0x00F0_0021 | 0x005A_0049 => {
                let path = self.rect_path(dl, dt, dl + dw, dt + dh);
                self.sync_clip();
                self.fill_brush(&path);
                return;
            }
            0x0055_0009 => return,
            _ => {}
        }
        let (iw, ih) = (i64::from(image.width), i64::from(image.height));
        let (sx0, sx1) = ordered(src[0], src[2]);
        let (sy0, sy1) = ordered(src[1], src[3]);
        let (cx0, cx1) = (i64::from(sx0).clamp(0, iw), i64::from(sx1).clamp(0, iw));
        let (cy0, cy1) = (i64::from(sy0).clamp(0, ih), i64::from(sy1).clamp(0, ih));
        if cx0 >= cx1 || cy0 >= cy1 {
            return;
        }
        let (cw, ch) = ((cx1 - cx0) as u32, (cy1 - cy0) as u32);
        let Some(len) = (cw as usize)
            .checked_mul(ch as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            return;
        };
        if !self.spend(len / 16) {
            return;
        }
        let mut pixels = Vec::new();
        if pixels.try_reserve_exact(len).is_err() {
            return;
        }
        for y in cy0..cy1 {
            let row = (y * iw + cx0) as usize * 4;
            pixels.extend_from_slice(&image.pixels[row..row + cw as usize * 4]);
        }
        for px in pixels.chunks_exact_mut(4) {
            let rgb = [px[0], px[1], px[2]];
            match alpha {
                Alpha::Ignore => px[3] = 255,
                Alpha::Blend {
                    constant,
                    per_pixel,
                } => {
                    let a = if per_pixel { px[3] } else { 255 };
                    if per_pixel && a > 0 && a < 255 {
                        for c in &mut px[..3] {
                            *c = ((u32::from(*c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255)
                                as u8;
                        }
                    }
                    px[3] = ((u32::from(a) * u32::from(constant) + 127) / 255) as u8;
                }
            }
            match rop {
                0x0033_0008 => {
                    for c in &mut px[..3] {
                        *c = 255 - *c;
                    }
                }
                // sprites OR or XOR a black background in, and AND a white one
                0x00EE_0086 | 0x0066_0046 if rgb == [0, 0, 0] => px[3] = 0,
                0x0088_00C6 if rgb == [255, 255, 255] => px[3] = 0,
                _ => {}
            }
            if key.is_some_and(|k| k[..3] == rgb) {
                px[3] = 0;
            }
        }
        let flip_x = (src[2] < 0) != (dest[2] < 0);
        let flip_y = (src[3] < 0) != (dest[3] < 0);
        let (left, right) = if flip_x { (dl + dw, dl) } else { (dl, dl + dw) };
        let (top, bottom) = if flip_y { (dt + dh, dt) } else { (dt, dt + dh) };
        let quad = [
            self.pt(left, top),
            self.pt(right, top),
            self.pt(left, bottom),
        ];
        let down =
            f64::from(cw) > dw * self.full.scale_x() || f64::from(ch) > dh * self.full.scale_y();
        let smooth = self.dc.stretch_mode == 4 || down;
        let cropped = Image {
            width: cw,
            height: ch,
            pixels,
        };
        self.sync_clip();
        self.image_target(&cropped, quad, smooth);
    }

    /// `GradientFill`: `verts` are x, y and 16-bit red, green, blue, alpha.
    pub fn gradient_fill(&mut self, verts: &[(i32, i32, [u16; 4])], items: &[[u32; 3]], mode: u32) {
        if self.bracket.is_some() {
            return;
        }
        for item in items {
            let get = |i: u32| verts.get(i as usize).copied();
            if mode == 2 {
                if let (Some(a), Some(b), Some(c)) = (get(item[0]), get(item[1]), get(item[2])) {
                    self.gradient_triangle([a, b, c]);
                }
            } else if let (Some(a), Some(b)) = (get(item[0]), get(item[1])) {
                self.gradient_rect(a, b, mode == 1);
            }
        }
    }

    fn gradient_rect(&mut self, a: (i32, i32, [u16; 4]), b: (i32, i32, [u16; 4]), vertical: bool) {
        let n = 256u32;
        let mut pixels = Vec::with_capacity(n as usize * 4);
        for i in 0..n {
            let t = f64::from(i) / f64::from(n - 1);
            for k in 0..4 {
                let (c0, c1) = (f64::from(a.2[k]), f64::from(b.2[k]));
                pixels.push(((c0 + (c1 - c0) * t) / 257.0 + 0.5) as u8);
            }
        }
        let (x0, y0, x1, y1) = (
            f64::from(a.0),
            f64::from(a.1),
            f64::from(b.0),
            f64::from(b.1),
        );
        let image = if vertical {
            Image {
                width: 1,
                height: n,
                pixels,
            }
        } else {
            Image {
                width: n,
                height: 1,
                pixels,
            }
        };
        let quad = [self.pt(x0, y0), self.pt(x1, y0), self.pt(x0, y1)];
        self.sync_clip();
        self.image_target(&image, quad, true);
    }

    fn gradient_triangle(&mut self, v: [(i32, i32, [u16; 4]); 3]) {
        let p: Vec<(f64, f64)> = v
            .iter()
            .map(|t| self.full.apply(f64::from(t.0), f64::from(t.1)))
            .collect();
        let (w, h) = (f64::from(self.out.0), f64::from(self.out.1));
        let min_x = p.iter().map(|q| q.0).fold(f64::MAX, f64::min).max(0.0);
        let max_x = p.iter().map(|q| q.0).fold(f64::MIN, f64::max).min(w);
        let min_y = p.iter().map(|q| q.1).fold(f64::MAX, f64::min).max(0.0);
        let max_y = p.iter().map(|q| q.1).fold(f64::MIN, f64::max).min(h);
        if !(min_x < max_x && min_y < max_y) {
            return;
        }
        let (x0, y0) = (m::floor(min_x) as u32, m::floor(min_y) as u32);
        let (x1, y1) = (m::ceil(max_x) as u32, m::ceil(max_y) as u32);
        let (iw, ih) = (x1 - x0, y1 - y0);
        let det = (p[1].1 - p[2].1) * (p[0].0 - p[2].0) + (p[2].0 - p[1].0) * (p[0].1 - p[2].1);
        if det.abs() < 1e-9 || !self.spend((iw as usize).saturating_mul(ih as usize) / 16) {
            return;
        }
        let mut pixels = Vec::new();
        if pixels
            .try_reserve_exact(iw as usize * ih as usize * 4)
            .is_err()
        {
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let l0 =
                    ((p[1].1 - p[2].1) * (px - p[2].0) + (p[2].0 - p[1].0) * (py - p[2].1)) / det;
                let l1 =
                    ((p[2].1 - p[0].1) * (px - p[2].0) + (p[0].0 - p[2].0) * (py - p[2].1)) / det;
                let l2 = 1.0 - l0 - l1;
                if l0 < -1e-6 || l1 < -1e-6 || l2 < -1e-6 {
                    pixels.extend_from_slice(&[0; 4]);
                    continue;
                }
                for k in 0..4 {
                    let c = f64::from(v[0].2[k]) * l0
                        + f64::from(v[1].2[k]) * l1
                        + f64::from(v[2].2[k]) * l2;
                    pixels.push((c / 257.0 + 0.5).clamp(0.0, 255.0) as u8);
                }
            }
        }
        let image = Image {
            width: iw,
            height: ih,
            pixels,
        };
        let quad = [
            Point::new(x0 as f32, y0 as f32),
            Point::new(x1 as f32, y0 as f32),
            Point::new(x0 as f32, y1 as f32),
        ];
        self.sync_clip();
        self.image_target(&image, quad, false);
    }

    /// `ExtTextOut` and friends. `dx` are advances in logical units, `rect` the options' rectangle.
    pub fn text_out(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        dx: Option<&[i32]>,
        options: u32,
        rect: Option<[i32; 4]>,
    ) {
        if self.bracket.is_some() || text.is_empty() || !self.spend(text.len()) {
            return;
        }
        let update_cp = self.dc.text_align & 1 != 0;
        let (lx, ly) = if update_cp {
            self.dc.pos
        } else {
            (f64::from(x), f64::from(y))
        };
        let at = self.pt(lx, ly);
        let spec = &self.dc.font;
        let em = match spec.height {
            h if h < 0 => -f64::from(h),
            0 => 12.0,
            h => f64::from(h) / 1.12,
        };
        let esc = f64::from(spec.escapement) / 10.0;
        let (vx, vy) = self
            .full
            .apply_vec(m::cos(esc.to_radians()), -m::sin(esc.to_radians()));
        let font = Font {
            face: spec.face.clone(),
            size: (em * self.full.scale_y()) as f32,
            weight: if spec.weight == 0 { 400 } else { spec.weight },
            italic: spec.italic,
            underline: spec.underline,
            strikeout: spec.strikeout,
            angle: m::atan2(-vy, vx).to_degrees() as f32,
        };
        // the file has one advance per UTF-16 unit; a character takes the sum of its units
        let count = text.chars().map(char::len_utf16).sum::<usize>();
        let advances: Option<Vec<f32>> = dx.filter(|d| d.len() >= count).map(|d| {
            let mut rest = &d[..count];
            text.chars()
                .map(|c| {
                    let (own, tail) = rest.split_at(c.len_utf16());
                    rest = tail;
                    let sum: i64 = own.iter().map(|v| i64::from(*v)).sum();
                    (sum as f64 * self.full.scale_x()) as f32
                })
                .collect()
        });
        let ta = self.dc.text_align;
        let halign = match ta & 6 {
            6 => HAlign::Center,
            2 => HAlign::Right,
            _ => HAlign::Left,
        };
        let valign = match ta & 24 {
            24 => VAlign::Baseline,
            8 => VAlign::Bottom,
            _ => VAlign::Top,
        };
        self.sync_clip();
        let saved_clip = self.dc.clip.clone();
        if let Some(r) = rect {
            let path = self.clip_rect_path(r);
            if options & 2 != 0 {
                self.fill_target(&path, &Paint::Solid(self.dc.bk_color));
            }
            if options & 4 != 0 {
                self.push_clip(path);
                self.sync_clip();
            }
        }
        let background = (self.dc.opaque_bk && options & 2 == 0).then_some(self.dc.bk_color);
        let run = TextRun {
            text,
            origin: at,
            font: &font,
            color: self.dc.text_color,
            halign,
            valign,
            background,
            advances: advances.as_deref(),
        };
        self.target.draw_text(&run);
        if options & 4 != 0 {
            self.dc.clip = saved_clip;
            self.clip_dirty = true;
            self.sync_clip();
        }
        if let (true, Some(d)) = (update_cp, dx) {
            let sum: i64 = d.iter().take(count).map(|v| i64::from(*v)).sum();
            self.dc.pos.0 += sum as f64;
        }
    }

    pub fn brush_of(&self, index: usize) -> Option<Brush> {
        match self.object(index)? {
            super::state::Object::Brush(b) => Some(b.clone()),
            _ => None,
        }
    }
}

fn ordered(start: i32, len: i32) -> (i32, i32) {
    let end = start.saturating_add(len);
    (start.min(end), start.max(end))
}

/// Single-byte text as Latin-1.
pub(crate) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// UTF-16 text, bad surrogates as the replacement character.
pub(crate) fn utf16(units: impl Iterator<Item = u16>) -> String {
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// A packed DIB: header, palette and pixels in one run, as in a WMF record or the clipboard.
pub(crate) fn dib_packed(p: &mut Player<'_>, data: &[u8]) -> Option<(Image, bool)> {
    if !p.spend_work(claimed_pixels(data)?) {
        return None;
    }
    let limits = p.limits;
    let size = bmp::u32le(data, 0).ok()? as usize;
    let bottom_up = if size == 12 {
        true
    } else {
        (bmp::u32le(data, 8).ok()? as i32) > 0
    };
    let mut pixels = Vec::new();
    let dib = bmp::decode_dib(data, None, false, &limits, &mut pixels).ok()?;
    Some((
        Image {
            width: dib.width,
            height: dib.height,
            pixels,
        },
        bottom_up,
    ))
}
