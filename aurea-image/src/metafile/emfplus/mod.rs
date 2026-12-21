//! EMF+ ([MS-EMFPLUS]) records carried in `EMR_COMMENT`, played on the GDI machine's target.
//!
//! Once an EMF+ header is seen the GDI drawing records are skipped, except the ones after a
//! `GetDC` record up to the next EMF+ record. Coordinates go through the world and page
//! transforms to the reference device, then through the same mapping the GDI records use.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::cognitive_complexity,
    clippy::too_many_lines
)]

mod brush;
mod draw;
mod image;
mod path;
mod pen;
mod region;
mod text;

use super::player::Player;
use super::read::{f32le, u16le, u32le};
use super::state::Xform;
use super::target::{Path, Rgba};
use crate::Limits;
use alloc::rc::Rc;
use alloc::vec::Vec;
use aurea_raster::math::double as m;
use brush::Brush;
use path::Wp;

const COMMENT_ID: u32 = 0x2B46_4D45;
/// Saved states, objects and bytes of one continued object a file may hold.
const MAX_SAVED: usize = 1 << 12;
const MAX_OBJECT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
enum Object {
    Brush(Rc<Brush>),
    Pen(Rc<pen::Pen>),
    Path(Rc<Wp>),
    Region(Rc<region::Node>),
    Image(Rc<image::Img>),
    Font(Rc<text::FontObj>),
    Format(text::Format),
    Other,
}

struct Saved {
    index: u32,
    world: Xform,
    page_unit: u32,
    page_scale: f64,
    nearest: bool,
    clip: Rc<Vec<Path>>,
}

struct Pending {
    ty: u8,
    id: u8,
    total: usize,
    data: Vec<u8>,
}

/// The EMF+ graphics state and object table.
pub(super) struct Plus {
    depth: u8,
    active: bool,
    in_dc: bool,
    dpi: (f64, f64),
    world: Xform,
    page_unit: u32,
    page_scale: f64,
    /// Images are drawn without smoothing.
    nearest: bool,
    objects: Vec<Option<Object>>,
    pending: Option<Pending>,
    stack: Vec<Saved>,
}

/// An ARGB value as the files store it, blue first.
fn argb(d: &[u8], at: usize) -> Option<Rgba> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some([b[2], b[1], b[0], b[3]])
}

fn matrix(d: &[u8], at: usize) -> Option<Xform> {
    let f = |o: usize| f32le(d, at + o).map(f64::from);
    Some(Xform {
        a: f(0)?,
        b: f(4)?,
        c: f(8)?,
        d: f(12)?,
        e: f(16)?,
        f: f(20)?,
    })
}

/// EMF+ pixels in one unit of the given `UnitType` at `dpi`.
fn unit_scale(unit: u32, dpi: f64) -> f64 {
    match unit {
        1 => dpi / 75.0,
        3 => dpi / 72.0,
        4 => dpi,
        5 => dpi / 300.0,
        6 => dpi / 25.4,
        _ => 1.0,
    }
}

/// A rectangle as x, y, width, height, from 16-bit integers or floats.
fn read_rect(d: &[u8], at: &mut usize, small: bool) -> Option<[f64; 4]> {
    let mut v = [0.0; 4];
    for (i, slot) in v.iter_mut().enumerate() {
        *slot = if small {
            f64::from(u16le(d, *at + i * 2)? as i16)
        } else {
            f64::from(f32le(d, *at + i * 4)?)
        };
    }
    *at += if small { 8 } else { 16 };
    Some(v)
}

impl Plus {
    pub fn new(depth: u8) -> Self {
        Self {
            depth,
            active: false,
            in_dc: false,
            dpi: (96.0, 96.0),
            world: Xform::ID,
            page_unit: 2,
            page_scale: 1.0,
            nearest: false,
            objects: alloc::vec![None; 256],
            pending: None,
            stack: Vec::new(),
        }
    }

    /// GDI drawing is skipped: an EMF+ header came and no `GetDC` section is open.
    pub fn gdi_blocked(&self) -> bool {
        self.active && !self.in_dc
    }

    /// Plays the EMF+ records of an `EMR_COMMENT` record, if it holds any. Returns whether it did.
    pub fn comment(&mut self, p: &mut Player<'_>, r: &[u8]) -> bool {
        if u32le(r, 12) != Some(COMMENT_ID) {
            return false;
        }
        let Some(len) = u32le(r, 8) else {
            return true;
        };
        let end = 12usize.saturating_add(len as usize).min(r.len());
        self.in_dc = false;
        let mut at = 16;
        while at + 12 <= end {
            let (Some(ty), Some(flags), Some(size), Some(dsize)) = (
                u16le(r, at),
                u16le(r, at + 2),
                u32le(r, at + 4),
                u32le(r, at + 8),
            ) else {
                break;
            };
            let size = size as usize;
            if size < 12 || at + size > end {
                break;
            }
            let data = &r[at + 12..at + size.min(12 + dsize as usize)];
            self.record(p, ty, flags, data);
            at += size;
        }
        true
    }

    fn record(&mut self, p: &mut Player<'_>, ty: u16, flags: u16, d: &[u8]) {
        match ty {
            0x4001 => self.header(d),
            0x4004 => {
                self.sync(p);
                self.in_dc = true;
            }
            0x4008 => self.object(p, flags, d),
            0x4025 | 0x4028 => self.save(p, u32le(d, 0)),
            0x4026 | 0x4029 => self.restore(p, u32le(d, 0)),
            0x4027 => self.begin_container(p, d),
            0x402A..=0x402F => self.transform(ty, flags, d),
            0x4030 => {
                self.page_unit = u32::from(flags & 0xFF);
                self.page_scale = f32le(d, 0).map_or(1.0, f64::from);
            }
            0x4021 => self.nearest = flags & 0xFF == 5,
            0x4031..=0x4035 => {
                self.clip_record(p, ty, flags, d);
            }
            0x4009..=0x401C | 0x4036 if self.active && !p.over_budget => {
                self.draw(p, ty, flags, d);
            }
            _ => {}
        }
    }

    fn header(&mut self, d: &[u8]) {
        self.active = true;
        let dpi = |at| u32le(d, at).filter(|v| *v > 0).map_or(96.0, f64::from);
        self.dpi = (dpi(8), dpi(12));
    }

    /// The map from world units to GDI device units, one EMF+ pixel being one device pixel.
    fn device(&self) -> Xform {
        let k = |dpi: f64| unit_scale(self.page_unit, dpi) * self.page_scale;
        self.world.then(&Xform {
            a: k(self.dpi.0),
            d: k(self.dpi.1),
            ..Xform::ID
        })
    }

    /// Points the GDI machine at the EMF+ transform before a record draws.
    fn sync(&self, p: &mut Player<'_>) {
        p.dc.map_mode = 1;
        p.dc.win_org = (0.0, 0.0);
        p.dc.vp_org = (0.0, 0.0);
        p.set_world(self.device());
    }

    fn object(&mut self, p: &Player<'_>, flags: u16, d: &[u8]) {
        let (ty, id) = (((flags >> 8) & 0x7F) as u8, (flags & 0xFF) as u8);
        let continued = flags & 0x8000 != 0;
        let more = self
            .pending
            .as_ref()
            .is_some_and(|q| q.ty == ty && q.id == id && q.data.len() < q.total);
        if more {
            let Some(q) = self.pending.as_mut() else {
                return;
            };
            let chunk = if u32le(d, 0) == u32::try_from(q.total).ok() {
                &d[4..]
            } else {
                d
            };
            q.data.extend_from_slice(chunk);
        } else if continued {
            let total = u32le(d, 0).map_or(usize::MAX, |t| t as usize);
            if total > MAX_OBJECT_BYTES {
                return;
            }
            self.pending = Some(Pending {
                ty,
                id,
                total,
                data: d.get(4..).unwrap_or_default().to_vec(),
            });
        } else {
            self.store(ty, id, d, &p.limits);
            return;
        }
        if let Some(q) = self.pending.take_if(|q| q.data.len() >= q.total) {
            let n = q.total.min(q.data.len());
            self.store(q.ty, q.id, &q.data[..n], &p.limits);
        }
    }

    fn store(&mut self, ty: u8, id: u8, d: &[u8], limits: &Limits) {
        let made = match ty {
            1 => brush::parse(d, limits).map(|b| Object::Brush(Rc::new(b))),
            2 => pen::parse(d, limits).map(|v| Object::Pen(Rc::new(v))),
            3 => path::parse(d).map(|v| Object::Path(Rc::new(v))),
            4 => region::parse(d).map(|v| Object::Region(Rc::new(v))),
            5 => image::parse(d, limits).map(|v| Object::Image(Rc::new(v))),
            6 => text::parse_font(d).map(|v| Object::Font(Rc::new(v))),
            7 => text::parse_format(d).map(Object::Format),
            _ => Some(Object::Other),
        };
        self.objects[usize::from(id)] = made;
    }

    fn get(&self, id: u32) -> Option<&Object> {
        self.objects.get(id as usize)?.as_ref()
    }

    /// The brush of a draw record: the inline colour when the S flag is set, else an object.
    fn brush(&self, flags: u16, v: u32) -> Option<Rc<Brush>> {
        if flags & 0x8000 != 0 {
            return argb(&v.to_le_bytes(), 0).map(|c| Rc::new(Brush::Solid(c)));
        }
        match self.get(v)? {
            Object::Brush(b) => Some(b.clone()),
            _ => None,
        }
    }

    fn pen_obj(&self, id: u32) -> Option<Rc<pen::Pen>> {
        match self.get(id)? {
            Object::Pen(v) => Some(v.clone()),
            _ => None,
        }
    }

    fn path_obj(&self, id: u32) -> Option<Rc<Wp>> {
        match self.get(id)? {
            Object::Path(v) => Some(v.clone()),
            _ => None,
        }
    }

    fn region_obj(&self, id: u32) -> Option<Rc<region::Node>> {
        match self.get(id)? {
            Object::Region(v) => Some(v.clone()),
            _ => None,
        }
    }

    fn image_obj(&self, id: u32) -> Option<Rc<image::Img>> {
        match self.get(id)? {
            Object::Image(v) => Some(v.clone()),
            _ => None,
        }
    }

    fn font_obj(&self, id: u32) -> Option<Rc<text::FontObj>> {
        match self.get(id)? {
            Object::Font(v) => Some(v.clone()),
            _ => None,
        }
    }

    fn format_obj(&self, id: u32) -> Option<text::Format> {
        match self.get(id)? {
            Object::Format(v) => Some(*v),
            _ => None,
        }
    }

    // ---- state ----

    fn save(&mut self, p: &Player<'_>, index: Option<u32>) {
        if self.stack.len() < MAX_SAVED {
            self.stack.push(Saved {
                index: index.unwrap_or(0),
                world: self.world,
                page_unit: self.page_unit,
                page_scale: self.page_scale,
                nearest: self.nearest,
                clip: p.dc.clip.clone(),
            });
        }
    }

    fn restore(&mut self, p: &mut Player<'_>, index: Option<u32>) {
        let want = index.unwrap_or(0);
        let Some(at) = self.stack.iter().rposition(|s| s.index == want) else {
            return;
        };
        self.stack.truncate(at + 1);
        let Some(s) = self.stack.pop() else {
            return;
        };
        self.world = s.world;
        self.page_unit = s.page_unit;
        self.page_scale = s.page_scale;
        self.nearest = s.nearest;
        p.dc.clip = s.clip;
        p.clip_dirty = true;
    }

    /// `BeginContainer`: the source rectangle becomes the destination one in the parent's units.
    fn begin_container(&mut self, p: &Player<'_>, d: &[u8]) {
        let r = |o: usize| f32le(d, o).map(f64::from);
        let (Some(dst), Some(src), Some(index)) = (
            [r(0), r(4), r(8), r(12)]
                .into_iter()
                .collect::<Option<Vec<_>>>(),
            [r(16), r(20), r(24), r(28)]
                .into_iter()
                .collect::<Option<Vec<_>>>(),
            u32le(d, 32),
        ) else {
            return;
        };
        self.save(p, Some(index));
        if src[2] != 0.0 && src[3] != 0.0 {
            let (sx, sy) = (dst[2] / src[2], dst[3] / src[3]);
            let map = Xform {
                a: sx,
                d: sy,
                e: dst[0] - src[0] * sx,
                f: dst[1] - src[1] * sy,
                ..Xform::ID
            };
            self.world = map.then(&self.world);
        }
    }

    fn transform(&mut self, ty: u16, flags: u16, d: &[u8]) {
        let f = |o: usize| f32le(d, o).map(f64::from);
        let step = match ty {
            0x402A => matrix(d, 0).map(|m| (m, true)),
            0x402B => {
                self.world = Xform::ID;
                return;
            }
            0x402C => matrix(d, 0).map(|m| (m, false)),
            0x402D => f(0).zip(f(4)).map(|(x, y)| {
                (
                    Xform {
                        e: x,
                        f: y,
                        ..Xform::ID
                    },
                    false,
                )
            }),
            0x402E => f(0).zip(f(4)).map(|(x, y)| {
                (
                    Xform {
                        a: x,
                        d: y,
                        ..Xform::ID
                    },
                    false,
                )
            }),
            _ => f(0).map(|deg| {
                let (s, c) = (m::sin(deg.to_radians()), m::cos(deg.to_radians()));
                (
                    Xform {
                        a: c,
                        b: s,
                        c: -s,
                        d: c,
                        ..Xform::ID
                    },
                    false,
                )
            }),
        };
        let Some((x, set)) = step else {
            return;
        };
        self.world = if set {
            x
        } else if flags & 0x2000 != 0 {
            self.world.then(&x)
        } else {
            x.then(&self.world)
        };
    }

    fn clip_record(&mut self, p: &mut Player<'_>, ty: u16, flags: u16, d: &[u8]) -> Option<()> {
        self.sync(p);
        let mode = u32::from((flags >> 8) & 0xF);
        match ty {
            0x4031 => p.reset_clip(),
            0x4032 => {
                let mut at = 0;
                let [x, y, w, h] = read_rect(d, &mut at, false)?;
                let path = Wp::rect(x, y, w, h).to_output(p);
                combine(p, mode, alloc::vec![path]);
            }
            0x4033 => {
                let wp = self.path_obj(u32::from(flags & 0xFF))?;
                let mut path = wp.to_output(p);
                path.fill_rule = super::target::FillRule::EvenOdd;
                combine(p, mode, alloc::vec![path]);
            }
            0x4034 => {
                let node = self.region_obj(u32::from(flags & 0xFF))?;
                combine(p, mode, region::to_paths(&node, p));
            }
            _ => {
                let (dx, dy) = (f64::from(f32le(d, 0)?), f64::from(f32le(d, 4)?));
                let (ox, oy) = p.full.apply_vec(dx, dy);
                p.shift_clip(ox, oy);
            }
        }
        Some(())
    }
}

/// Folds `paths`, which a point must be inside all of, into the clip by an EMF+ combine mode:
/// 0 replace, 1 intersect, 2 union, 3 xor, 4 exclude, 5 complement.
fn combine(p: &mut Player<'_>, mode: u32, paths: Vec<Path>) {
    let had = !p.dc.clip.is_empty();
    match mode {
        0 | 5 => p.reset_clip(),
        2 | 3 if had => p.reset_clip(),
        2 | 3 => return,
        4 => {
            if let [one] = paths.as_slice() {
                p.push_clip(Player::complement(one));
            }
            return;
        }
        _ => {}
    }
    for path in paths {
        p.push_clip(path);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    use crate::metafile::{MetaTarget, Paint, Path, Point, Stroke, TextRun, decode_metafile, play};
    use crate::{Image, Limits};
    use alloc::string::String;
    use alloc::vec::Vec;

    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const CLEAR: [u8; 4] = [0; 4];

    /// A 16 by 16 pixel EMF, ten device pixels to the millimetre, 254 dpi in the EMF+ header.
    struct File {
        buf: Vec<u8>,
        records: u32,
    }

    fn rec(ty: u16, flags: u16, data: &[u8]) -> Vec<u8> {
        let mut out = ty.to_le_bytes().to_vec();
        out.extend_from_slice(&flags.to_le_bytes());
        let padded = data.len().next_multiple_of(4);
        out.extend_from_slice(&((12 + padded) as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out.resize(12 + padded, 0);
        out
    }

    fn floats(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    /// ARGB as stored, blue first.
    fn argb(c: [u8; 4]) -> u32 {
        u32::from_le_bytes([c[2], c[1], c[0], c[3]])
    }

    impl File {
        fn new() -> Self {
            let mut f = Self {
                buf: Vec::new(),
                records: 0,
            };
            let side = 16i32;
            let mut body = Vec::new();
            for v in [0, 0, side - 1, side - 1, 0, 0, side * 10, side * 10] {
                body.extend_from_slice(&i32::to_le_bytes(v));
            }
            body.extend_from_slice(&0x464D_4520_u32.to_le_bytes());
            body.extend_from_slice(&0x0001_0000_u32.to_le_bytes());
            body.extend_from_slice(&[0; 8]);
            for v in [0, 0, 0, 0, 1000, 1000, 100, 100] {
                body.extend_from_slice(&i32::to_le_bytes(v));
            }
            f.gdi(1, &body);
            f.plus(&rec(
                0x4001,
                0,
                &[2, 0x10, 0xC0, 0xDB, 1, 0, 0, 0, 254, 0, 0, 0, 254, 0, 0, 0],
            ));
            f
        }

        fn gdi(&mut self, ty: u32, body: &[u8]) {
            let size = 8 + body.len().next_multiple_of(4);
            self.buf.extend_from_slice(&ty.to_le_bytes());
            self.buf.extend_from_slice(&(size as u32).to_le_bytes());
            self.buf.extend_from_slice(body);
            self.buf.resize(self.buf.len() + size - 8 - body.len(), 0);
            self.records += 1;
        }

        /// One comment record holding the EMF+ records.
        fn plus(&mut self, records: &[u8]) {
            let mut body = ((records.len() + 4) as u32).to_le_bytes().to_vec();
            body.extend_from_slice(&0x2B46_4D45_u32.to_le_bytes());
            body.extend_from_slice(records);
            self.gdi(70, &body);
        }

        fn finish(mut self) -> Vec<u8> {
            self.gdi(14, &[0, 0, 0, 0, 16, 0, 0, 0, 20, 0, 0, 0]);
            let (len, count) = (self.buf.len() as u32, self.records);
            self.buf[48..52].copy_from_slice(&len.to_le_bytes());
            self.buf[52..56].copy_from_slice(&count.to_le_bytes());
            self.buf
        }
    }

    fn render(bytes: &[u8]) -> Image {
        decode_metafile(bytes, 16, 16, &Limits::default()).unwrap()
    }

    fn px(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.pixels[at..at + 4].try_into().unwrap()
    }

    /// `FillRects` with an inline colour, one rectangle.
    fn fill_rect(c: [u8; 4], r: [f32; 4]) -> Vec<u8> {
        let mut d = argb(c).to_le_bytes().to_vec();
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&floats(&r));
        rec(0x400A, 0x8000, &d)
    }

    #[test]
    fn inline_colour_rect_fills_with_that_colour() {
        let mut f = File::new();
        f.plus(&fill_rect(BLUE, [2.0, 2.0, 8.0, 8.0]));
        let image = render(&f.finish());
        assert_eq!(px(&image, 5, 5), BLUE);
        assert_eq!(px(&image, 1, 1), CLEAR);
        assert_eq!(px(&image, 11, 5), CLEAR);
    }

    #[test]
    fn a_continued_object_is_joined_before_it_is_read() {
        let mut brush = 0xDBC0_1002_u32.to_le_bytes().to_vec();
        brush.extend_from_slice(&0u32.to_le_bytes());
        brush.extend_from_slice(&argb(RED).to_le_bytes());
        let (first, second) = brush.split_at(7);
        let mut one = (brush.len() as u32).to_le_bytes().to_vec();
        one.extend_from_slice(first);
        let mut f = File::new();
        let mut records = rec(0x4008, 0x8000 | 0x0100, &one);
        records.extend(rec(0x4008, 0x8000 | 0x0100, second));
        let mut fill = 0u32.to_le_bytes().to_vec();
        fill.extend_from_slice(&1u32.to_le_bytes());
        fill.extend_from_slice(&floats(&[0.0, 0.0, 16.0, 16.0]));
        records.extend(rec(0x400A, 0, &fill));
        f.plus(&records);
        assert_eq!(px(&render(&f.finish()), 8, 8), RED);
    }

    #[test]
    fn plain_gdi_plays_without_an_emf_plus_header_and_is_skipped_with_one() {
        let gdi_rect = |f: &mut File| {
            f.gdi(39, &[1, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0, 0, 0, 0, 0, 0, 0]);
            f.gdi(37, &[1, 0, 0, 0]);
            f.gdi(37, &[8, 0, 0, 0x80]);
            let mut r = Vec::new();
            for v in [0i32, 0, 16, 16] {
                r.extend_from_slice(&v.to_le_bytes());
            }
            f.gdi(43, &r);
        };
        let mut f = File::new();
        gdi_rect(&mut f);
        let with_header = render(&f.finish());
        assert_eq!(px(&with_header, 8, 8), CLEAR, "GDI drawing is skipped");

        let mut f = File::new();
        f.plus(&rec(0x4004, 0, &[]));
        gdi_rect(&mut f);
        let after_get_dc = render(&f.finish());
        assert_eq!(px(&after_get_dc, 8, 8), RED, "GDI after GetDC plays");
    }

    #[test]
    fn world_translate_moves_a_fill_and_restore_puts_it_back() {
        let mut f = File::new();
        let mut records = rec(0x4025, 0, &0u32.to_le_bytes());
        records.extend(rec(0x402D, 0, &floats(&[6.0, 0.0])));
        records.extend(fill_rect(BLUE, [0.0, 0.0, 4.0, 4.0]));
        records.extend(rec(0x4026, 0, &0u32.to_le_bytes()));
        records.extend(fill_rect(RED, [0.0, 8.0, 4.0, 4.0]));
        f.plus(&records);
        let image = render(&f.finish());
        assert_eq!(px(&image, 8, 2), BLUE, "moved by the translate");
        assert_eq!(px(&image, 2, 2), CLEAR);
        assert_eq!(px(&image, 2, 10), RED, "back at the origin after restore");
        assert_eq!(px(&image, 8, 10), CLEAR);
    }

    #[test]
    fn clip_rect_limits_later_fills_until_reset() {
        let mut f = File::new();
        let mut records = rec(0x4032, 0x0100, &floats(&[0.0, 0.0, 8.0, 16.0]));
        records.extend(fill_rect(BLUE, [0.0, 0.0, 16.0, 4.0]));
        records.extend(rec(0x4031, 0, &[]));
        records.extend(fill_rect(RED, [0.0, 8.0, 16.0, 4.0]));
        f.plus(&records);
        let image = render(&f.finish());
        assert_eq!(px(&image, 4, 2), BLUE);
        assert_eq!(px(&image, 12, 2), CLEAR, "outside the clip");
        assert_eq!(px(&image, 12, 10), RED, "clip is gone after the reset");
    }

    #[test]
    fn damaged_emf_plus_never_panics() {
        let mut f = File::new();
        let mut brush = 0xDBC0_1002_u32.to_le_bytes().to_vec();
        brush.extend_from_slice(&[0; 4]);
        brush.extend_from_slice(&argb(RED).to_le_bytes());
        let mut records = rec(0x4008, 0x0100, &brush);
        records.extend(rec(0x402D, 0, &floats(&[3.0, 4.0])));
        records.extend(fill_rect(BLUE, [1.0, 1.0, 9.0, 9.0]));
        records.extend(rec(0x4032, 0x0100, &floats(&[0.0, 0.0, 8.0, 8.0])));
        f.plus(&records);
        let file = f.finish();
        for cut in 0..file.len() {
            let _ = decode_metafile(&file[..cut], 16, 16, &Limits::default());
        }
        for at in 0..file.len() {
            for v in [0x00, 0xFF, 0x7F, 0x80] {
                let mut copy = file.clone();
                copy[at] = v;
                let _ = decode_metafile(&copy, 16, 16, &Limits::default());
            }
        }
    }

    /// Collects the text of every run.
    #[derive(Default)]
    struct Words(Vec<String>);

    impl MetaTarget for Words {
        fn fill_path(&mut self, _: &Path, _: &Paint<'_>) {}
        fn stroke_path(&mut self, _: &Path, _: &Stroke) {}
        fn draw_image(&mut self, _: &Image, _: [Point; 3], _: bool) {}
        fn draw_text(&mut self, run: &TextRun<'_>) {
            self.0.push(run.text.into());
        }
    }

    /// A driver string of three characters, with `pad` bytes between glyphs and positions.
    fn driver_string(pad: usize) -> Vec<u8> {
        let mut font = 0u32.to_le_bytes().to_vec();
        font.extend_from_slice(&floats(&[10.0]));
        for v in [2u32, 0, 0, 1] {
            font.extend_from_slice(&v.to_le_bytes());
        }
        font.extend_from_slice(&[b'A', 0]);
        let mut d = argb(BLUE).to_le_bytes().to_vec();
        for v in [1u32, 0, 3] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        for c in *b"abc" {
            d.extend_from_slice(&[c, 0]);
        }
        d.resize(d.len() + pad, 0);
        for x in [1.0, 5.0, 9.0] {
            d.extend_from_slice(&floats(&[x, 8.0]));
        }
        let mut records = rec(0x4008, 0x0600, &font);
        records.extend(rec(0x4036, 0x8000, &d));
        records
    }

    #[test]
    fn a_driver_string_of_odd_length_is_drawn_with_or_without_padding() {
        for pad in [0, 2] {
            let mut f = File::new();
            f.plus(&driver_string(pad));
            let mut words = Words::default();
            play(&f.finish(), &mut words, 16, 16).unwrap();
            assert_eq!(words.0, ["abc"], "pad {pad}");
        }
    }
}
