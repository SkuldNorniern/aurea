//! The GDI machine: record parsers call these, and shapes, images and text reach the target in
//! output pixels.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::too_many_arguments
)]

use super::state::Rects;
use super::state::{Brush, Dc, FontSpec, MM_ANISOTROPIC, MM_ISOTROPIC, Object, Pen, Xform};
use super::target::{
    Cap, FillRule, Join, MetaTarget, Paint, Path, Point, Rgba, Segment, Stroke, Tile,
};
use crate::{Image, Limits};
use alloc::rc::Rc;
use alloc::vec::Vec;
use aurea_raster::math::double as m;
use core::f64::consts::{FRAC_PI_2, TAU};
use core::mem::replace;

/// Total path points one file may make, so a hostile file cannot grow memory without bound.
const POINT_BUDGET: usize = 16 * 1024 * 1024;
/// Object table size cap.
const MAX_OBJECTS: usize = 1 << 16;
/// Saved device contexts one file may stack.
const MAX_SAVED: usize = 1 << 12;
/// An edge far outside any output, for the complement of a clip rectangle.
const FAR: f32 = 1.0e6;

pub(crate) type P = (f64, f64);

pub(crate) struct Player<'t> {
    pub(super) target: &'t mut dyn MetaTarget,
    pub(super) limits: Limits,
    pub(super) out: (u32, u32),
    pub(super) base: Xform,
    pub(super) base_scale: f64,
    ppmm: (f64, f64),
    fixed_viewport: bool,
    pub dc: Dc,
    saved: Vec<Dc>,
    objects: Vec<Option<Object>>,
    pub(super) bracket: Option<Path>,
    finished: Option<Path>,
    fig_open: bool,
    fig_start: P,
    pub(super) clip_dirty: bool,
    budget: usize,
    /// Pixels still to be touched, from `Limits::max_work`.
    work: u64,
    pub(super) full: Xform,
    /// Set when a limit stopped the replay.
    pub over_budget: bool,
}

/// How an arc joins what came before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    Move,
    Line,
}

impl<'t> Player<'t> {
    /// A player for `target` drawing a picture whose frame is `frame` (left, top, right, bottom in
    /// device units) into `out` pixels. `ppmm` is the device pixels to the millimetre.
    pub fn new(
        target: &'t mut dyn MetaTarget,
        limits: Limits,
        out: (u32, u32),
        frame: [f64; 4],
        ppmm: (f64, f64),
    ) -> Self {
        let fw = (frame[2] - frame[0]).abs().max(1e-9);
        let fh = (frame[3] - frame[1]).abs().max(1e-9);
        let sx = f64::from(out.0) / fw;
        let sy = f64::from(out.1) / fh;
        let base = Xform {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            e: -frame[0].min(frame[2]) * sx,
            f: -frame[1].min(frame[3]) * sy,
        };
        let mut player = Self {
            target,
            limits,
            out,
            base,
            base_scale: m::sqrt(sx * sy),
            ppmm,
            fixed_viewport: false,
            dc: Dc::new(),
            saved: Vec::new(),
            objects: Vec::new(),
            bracket: None,
            finished: None,
            fig_open: false,
            fig_start: (0.0, 0.0),
            clip_dirty: false,
            budget: POINT_BUDGET,
            work: limits.max_work,
            full: Xform::ID,
            over_budget: false,
        };
        player.recalc();
        player.target.begin(out.0, out.1);
        player
    }

    /// WMF has no device of its own: the window is mapped onto `frame` and viewport records are
    /// ignored.
    pub fn use_window_frame(&mut self, frame: [f64; 4]) {
        self.fixed_viewport = true;
        self.dc.map_mode = MM_ANISOTROPIC;
        let (l, t) = (frame[0].min(frame[2]), frame[1].min(frame[3]));
        let (w, h) = (
            (frame[2] - frame[0]).abs().max(1.0),
            (frame[3] - frame[1]).abs().max(1.0),
        );
        self.dc.win_org = (l, t);
        self.dc.vp_org = (l, t);
        self.dc.win_ext = (w, h);
        self.dc.vp_ext = (w, h);
        self.recalc();
    }

    fn recalc(&mut self) {
        let page = self.dc.page_to_device(self.ppmm);
        self.full = self.dc.world.then(&page).then(&self.base);
    }

    pub(super) fn spend(&mut self, n: usize) -> bool {
        if self.over_budget {
            return false;
        }
        if n > self.budget {
            self.over_budget = true;
            return false;
        }
        self.budget -= n;
        true
    }

    /// Pixels of the drawing budget not spent yet.
    pub(super) fn work_left(&self) -> u64 {
        self.work
    }

    /// Spends `n` pixels of the drawing budget that `Limits::max_work` sets.
    pub(super) fn spend_work(&mut self, n: u64) -> bool {
        if self.over_budget {
            return false;
        }
        if n > self.work {
            self.over_budget = true;
            return false;
        }
        self.work -= n;
        true
    }

    /// The canvas pixels in the box of `path` grown by `grow`, and one at the least.
    fn path_area(&self, path: &Path, grow: f64) -> u64 {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        let mut add = |p: &Point| {
            let (x, y) = (f64::from(p.x), f64::from(p.y));
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        };
        for s in &path.segments {
            match s {
                Segment::Move(a) | Segment::Line(a) => add(a),
                Segment::Cubic(a, b, c) => [a, b, c].into_iter().for_each(&mut add),
                Segment::Close => {}
            }
        }
        self.box_area([x0, y0, x1, y1], grow)
    }

    fn box_area(&self, [x0, y0, x1, y1]: [f64; 4], grow: f64) -> u64 {
        let (w, h) = (f64::from(self.out.0), f64::from(self.out.1));
        let across = (x1 + grow).min(w) - (x0 - grow).max(0.0);
        let down = (y1 + grow).min(h) - (y0 - grow).max(0.0);
        if !(across > 0.0 && down > 0.0) {
            return 1;
        }
        (m::ceil(across) as u64 + 1) * (m::ceil(down) as u64 + 1)
    }

    /// Fills `path` on the target, spending the pixels of its box.
    pub(super) fn fill_target(&mut self, path: &Path, paint: &Paint<'_>) {
        let area = self.path_area(path, 1.0);
        if self.spend_work(area) {
            self.target.fill_path(path, paint);
        }
    }

    /// Strokes `path` on the target, spending the pixels of its box and the stroke around it.
    pub(super) fn stroke_target(&mut self, path: &Path, stroke: &Stroke) {
        let reach = f64::from(stroke.width) * f64::from(stroke.miter_limit).max(1.0) / 2.0 + 1.0;
        let area = self.path_area(path, reach);
        if self.spend_work(area) {
            self.target.stroke_path(path, stroke);
        }
    }

    /// Draws `image` on the quad, spending the pixels of its box and of the image.
    pub(super) fn image_target(&mut self, image: &Image, quad: [Point; 3], smooth: bool) {
        let [a, b, c] = quad.map(|q| (f64::from(q.x), f64::from(q.y)));
        let d = (b.0 + c.0 - a.0, b.1 + c.1 - a.1);
        let xs = [a.0, b.0, c.0, d.0];
        let ys = [a.1, b.1, c.1, d.1];
        let lo = |v: [f64; 4]| v.into_iter().fold(f64::MAX, f64::min);
        let hi = |v: [f64; 4]| v.into_iter().fold(f64::MIN, f64::max);
        let area = self.box_area([lo(xs), lo(ys), hi(xs), hi(ys)], 1.0);
        let copy = u64::from(image.width) * u64::from(image.height);
        if self.spend_work(area.saturating_add(copy)) {
            self.target.draw_image(image, quad, smooth);
        }
    }

    pub fn pt(&self, x: f64, y: f64) -> Point {
        let (x, y) = self.full.apply(x, y);
        Point::new(x as f32, y as f32)
    }

    pub(super) fn sync_clip(&mut self) {
        if self.clip_dirty {
            // a clip that is not a rectangle costs a pass over a mask the size of the canvas
            let canvas = u64::from(self.out.0) * u64::from(self.out.1);
            if !self.dc.clip.is_empty() && !self.spend_work(canvas / 16 + 1) {
                return;
            }
            self.target.set_clip(&self.dc.clip);
            self.clip_dirty = false;
        }
    }

    pub(super) fn new_path(&self) -> Path {
        Path {
            segments: Vec::new(),
            fill_rule: if self.dc.winding {
                FillRule::NonZero
            } else {
                FillRule::EvenOdd
            },
        }
    }

    // ---- state ----

    pub fn set_map_mode(&mut self, mode: u32) {
        if (1..=8).contains(&mode) {
            self.dc.map_mode = mode;
            self.recalc();
        }
    }

    pub fn set_window_ext(&mut self, x: i32, y: i32) {
        if x != 0 && y != 0 && self.is_free_mode() {
            self.dc.win_ext = (f64::from(x), f64::from(y));
            self.dc.fit_isotropic();
            self.recalc();
        }
    }

    pub fn set_window_org(&mut self, x: i32, y: i32) {
        self.dc.win_org = (f64::from(x), f64::from(y));
        self.recalc();
    }

    pub fn offset_window_org(&mut self, x: i32, y: i32) {
        self.dc.win_org.0 += f64::from(x);
        self.dc.win_org.1 += f64::from(y);
        self.recalc();
    }

    pub fn set_viewport_ext(&mut self, x: i32, y: i32) {
        if !self.fixed_viewport && x != 0 && y != 0 && self.is_free_mode() {
            self.dc.vp_ext = (f64::from(x), f64::from(y));
            self.dc.fit_isotropic();
            self.recalc();
        }
    }

    pub fn set_viewport_org(&mut self, x: i32, y: i32) {
        if !self.fixed_viewport {
            self.dc.vp_org = (f64::from(x), f64::from(y));
            self.recalc();
        }
    }

    pub fn offset_viewport_org(&mut self, x: i32, y: i32) {
        if !self.fixed_viewport {
            self.dc.vp_org.0 += f64::from(x);
            self.dc.vp_org.1 += f64::from(y);
            self.recalc();
        }
    }

    pub fn scale_window_ext(&mut self, xn: i32, xd: i32, yn: i32, yd: i32) {
        if xd != 0 && yd != 0 && self.is_free_mode() {
            let (w, h) = self.dc.win_ext;
            self.dc.win_ext = (
                w * f64::from(xn) / f64::from(xd),
                h * f64::from(yn) / f64::from(yd),
            );
            if self.dc.win_ext.0 == 0.0 || self.dc.win_ext.1 == 0.0 {
                self.dc.win_ext = (w, h);
            }
            self.dc.fit_isotropic();
            self.recalc();
        }
    }

    pub fn scale_viewport_ext(&mut self, xn: i32, xd: i32, yn: i32, yd: i32) {
        if !self.fixed_viewport && xd != 0 && yd != 0 && self.is_free_mode() {
            let (w, h) = self.dc.vp_ext;
            self.dc.vp_ext = (
                w * f64::from(xn) / f64::from(xd),
                h * f64::from(yn) / f64::from(yd),
            );
            if self.dc.vp_ext.0 == 0.0 || self.dc.vp_ext.1 == 0.0 {
                self.dc.vp_ext = (w, h);
            }
            self.dc.fit_isotropic();
            self.recalc();
        }
    }

    fn is_free_mode(&self) -> bool {
        matches!(self.dc.map_mode, MM_ISOTROPIC | MM_ANISOTROPIC)
    }

    pub fn set_world(&mut self, x: Xform) {
        self.dc.world = x;
        self.recalc();
    }

    /// `ModifyWorldTransform`: 1 identity, 2 left multiply, 3 right multiply, 4 set.
    pub fn modify_world(&mut self, x: Xform, mode: u32) {
        let old = self.dc.world;
        self.dc.world = match mode {
            1 => Xform::ID,
            2 => x.then(&old),
            3 => old.then(&x),
            4 => x,
            _ => old,
        };
        self.recalc();
    }

    pub fn save(&mut self) {
        if self.saved.len() < MAX_SAVED {
            self.saved.push(self.dc.clone());
        }
    }

    /// `RestoreDC`: `rel` is negative to go back that many saves, positive for an absolute level
    /// counted from one.
    pub fn restore(&mut self, rel: i32) {
        let depth = self.saved.len();
        let target = if rel < 0 {
            depth.checked_sub(rel.unsigned_abs() as usize)
        } else {
            (rel as usize).checked_sub(1)
        };
        let Some(level) = target.filter(|&l| l < depth) else {
            return;
        };
        let dc = self.saved[level].clone();
        self.saved.truncate(level);
        self.dc = dc;
        self.clip_dirty = true;
        self.recalc();
    }

    // ---- objects ----

    pub fn create_at(&mut self, index: usize, object: Object) {
        if index >= MAX_OBJECTS {
            return;
        }
        if self.objects.len() <= index {
            self.objects.resize(index + 1, None);
        }
        self.objects[index] = Some(object);
    }

    /// Puts `object` in the lowest free slot, as WMF does.
    pub fn create_next(&mut self, object: Object) {
        if let Some(slot) = self.objects.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(object);
        } else if self.objects.len() < MAX_OBJECTS {
            self.objects.push(Some(object));
        }
    }

    pub fn delete_object(&mut self, index: usize) {
        if let Some(slot) = self.objects.get_mut(index) {
            *slot = None;
        }
    }

    pub fn object(&self, index: usize) -> Option<&Object> {
        self.objects.get(index)?.as_ref()
    }

    pub fn select(&mut self, index: usize) {
        match self.object(index).cloned() {
            Some(Object::Pen(pen)) => self.dc.pen = pen,
            Some(Object::Brush(brush)) => self.dc.brush = brush,
            Some(Object::Font(font)) => self.dc.font = font,
            _ => {}
        }
    }

    /// `SelectObject` with a stock object number.
    pub fn select_stock(&mut self, number: u32) {
        let gray = |v: u8| Brush::Solid([v, v, v, 255]);
        match number {
            0 => self.dc.brush = gray(255),
            1 => self.dc.brush = gray(0xC0),
            2 => self.dc.brush = gray(0x80),
            3 => self.dc.brush = gray(0x40),
            4 => self.dc.brush = gray(0),
            5 => self.dc.brush = Brush::Null,
            6 => self.dc.pen = Pen::solid([255, 255, 255, 255]),
            7 => self.dc.pen = Pen::solid([0, 0, 0, 255]),
            8 => self.dc.pen = Pen::null(),
            10..=14 | 16 | 17 => self.dc.font = FontSpec::stock(400),
            18 => self.dc.brush = Brush::Solid(self.dc.bk_color),
            19 => self.dc.pen = Pen::solid(self.dc.text_color),
            _ => {}
        }
    }

    pub fn set_text_color(&mut self, c: Rgba) {
        self.dc.text_color = c;
    }

    pub fn set_bk_color(&mut self, c: Rgba) {
        self.dc.bk_color = c;
    }

    // ---- shapes ----

    /// Draws or records a finished device-space shape. `cont` means it continues from the current
    /// point rather than starting its own figure.
    fn shape(&mut self, path: Path, fill: bool, stroke: bool, cont: bool) {
        if !self.spend(path.segments.len()) {
            return;
        }
        if let Some(bracket) = &mut self.bracket {
            let skip = usize::from(cont && self.fig_open);
            bracket
                .segments
                .extend_from_slice(&path.segments[skip.min(path.segments.len())..]);
            self.fig_open = !matches!(path.segments.last(), Some(Segment::Close));
            return;
        }
        if self.dc.rop2 == 11 {
            return;
        }
        self.sync_clip();
        if fill {
            self.fill_brush(&path);
        }
        if stroke {
            self.stroke_pen(&path);
        }
    }

    pub(super) fn fill_brush(&mut self, path: &Path) {
        match self.dc.brush.clone() {
            Brush::Null => {}
            Brush::Solid(c) => self.fill_target(path, &Paint::Solid(c)),
            Brush::Hatch { style, color } => {
                if self.dc.opaque_bk {
                    self.fill_target(path, &Paint::Solid(self.dc.bk_color));
                }
                let tile = hatch_tile(style, color);
                let paint = Paint::Tile(self.tile(&tile, 8, 8));
                self.fill_target(path, &paint);
            }
            Brush::Pattern(image) => {
                let tile = self.tile(&image.pixels, image.width, image.height);
                self.fill_target(path, &Paint::Tile(tile));
            }
        }
    }

    fn tile<'a>(&self, rgba: &'a [u8], width: u32, height: u32) -> Tile<'a> {
        let (x, y) = self.base.apply(self.dc.brush_org.0, self.dc.brush_org.1);
        let mut tile = Tile {
            width,
            height,
            rgba,
            origin: Point::new(x as f32, y as f32),
        };
        tile.origin = Point::new(tile.origin.x, tile.origin.y);
        tile
    }

    pub(super) fn stroke_pen(&mut self, path: &Path) {
        if let Some(stroke) = self.stroke_style() {
            self.stroke_target(path, &stroke);
        }
    }

    pub fn stroke_style(&self) -> Option<Stroke> {
        let pen = &self.dc.pen;
        if pen.style & 0xFF == 5 || pen.color[3] == 0 {
            return None;
        }
        let one = self.base_scale.max(1.0);
        let width = if pen.cosmetic || pen.width <= 0.0 {
            one
        } else {
            (pen.width * self.full.scale()).max(1.0)
        };
        let unit = width.max(one);
        let cosmetic_dash = |on: &[f64]| on.iter().map(|v| (v * one) as f32).collect::<Vec<_>>();
        let geometric_dash = |on: &[f64]| on.iter().map(|v| (v * unit) as f32).collect::<Vec<_>>();
        let dash = match (pen.style & 0xFF, pen.cosmetic) {
            (1, true) => cosmetic_dash(&[18.0, 6.0]),
            (2, true) => cosmetic_dash(&[3.0, 3.0]),
            (3, true) => cosmetic_dash(&[9.0, 6.0, 3.0, 6.0]),
            (4, true) => cosmetic_dash(&[9.0, 3.0, 3.0, 3.0, 3.0, 3.0]),
            (1, false) => geometric_dash(&[3.0, 1.0]),
            (2, false) => geometric_dash(&[1.0, 1.0]),
            (3, false) => geometric_dash(&[3.0, 1.0, 1.0, 1.0]),
            (4, false) => geometric_dash(&[3.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
            (7, _) => {
                let scale = if pen.cosmetic { one } else { self.full.scale() };
                pen.dashes.iter().map(|v| (v * scale) as f32).collect()
            }
            _ => Vec::new(),
        };
        let dash = if dash.iter().all(|v| v.is_finite() && *v > 0.0) {
            dash
        } else {
            Vec::new()
        };
        Some(Stroke {
            width: width as f32,
            color: pen.color,
            cap: if dash.is_empty() || !pen.cosmetic {
                pen.cap
            } else {
                Cap::Butt
            },
            join: pen.join,
            miter_limit: self.dc.miter_limit as f32,
            dash,
        })
    }

    pub fn move_to(&mut self, x: i32, y: i32) {
        let p = (f64::from(x), f64::from(y));
        self.dc.pos = p;
        if let Some(bracket) = &mut self.bracket {
            let at = self.full.apply(p.0, p.1);
            bracket
                .segments
                .push(Segment::Move(Point::new(at.0 as f32, at.1 as f32)));
            self.fig_open = true;
            self.fig_start = p;
        }
    }

    pub fn line_to(&mut self, x: i32, y: i32) {
        let from = self.dc.pos;
        let to = (f64::from(x), f64::from(y));
        let mut path = self.new_path();
        path.segments.push(Segment::Move(self.pt(from.0, from.1)));
        path.segments.push(Segment::Line(self.pt(to.0, to.1)));
        self.shape(path, false, true, true);
        self.dc.pos = to;
    }

    pub fn close_figure(&mut self) {
        if let (Some(bracket), true) = (&mut self.bracket, self.fig_open) {
            bracket.segments.push(Segment::Close);
            self.fig_open = false;
            self.dc.pos = self.fig_start;
        }
    }

    /// `Polyline` and `PolylineTo`.
    pub fn polyline(&mut self, pts: &[P], to: bool) {
        if pts.is_empty() || !self.spend(pts.len()) {
            return;
        }
        let mut path = self.new_path();
        let mut first = true;
        if to {
            let c = self.dc.pos;
            path.segments.push(Segment::Move(self.pt(c.0, c.1)));
            first = false;
        }
        for &(x, y) in pts {
            let p = self.pt(x, y);
            path.segments.push(if first {
                Segment::Move(p)
            } else {
                Segment::Line(p)
            });
            first = false;
        }
        if !to {
            self.fig_start = pts[0];
        }
        self.shape(path, false, true, to);
        if let Some(last) = pts.last() {
            self.dc.pos = *last;
        }
    }

    pub fn polygon(&mut self, pts: &[P]) {
        if pts.len() < 2 || !self.spend(pts.len()) {
            return;
        }
        let mut path = self.new_path();
        self.add_ring(&mut path, pts);
        self.shape(path, true, true, false);
    }

    pub fn poly_polygon(&mut self, rings: &[Vec<P>]) {
        let mut path = self.new_path();
        for ring in rings {
            if ring.len() >= 2 && self.spend(ring.len()) {
                self.add_ring(&mut path, ring);
            }
        }
        self.shape(path, true, true, false);
    }

    pub fn poly_polyline(&mut self, rings: &[Vec<P>]) {
        let mut path = self.new_path();
        for ring in rings {
            if ring.is_empty() || !self.spend(ring.len()) {
                continue;
            }
            for (i, &(x, y)) in ring.iter().enumerate() {
                let p = self.pt(x, y);
                path.segments.push(if i == 0 {
                    Segment::Move(p)
                } else {
                    Segment::Line(p)
                });
            }
        }
        self.shape(path, false, true, false);
    }

    fn add_ring(&self, path: &mut Path, pts: &[P]) {
        for (i, &(x, y)) in pts.iter().enumerate() {
            let p = self.pt(x, y);
            path.segments.push(if i == 0 {
                Segment::Move(p)
            } else {
                Segment::Line(p)
            });
        }
        path.segments.push(Segment::Close);
    }

    /// `PolyBezier` (the first point starts it) and `PolyBezierTo` (from the current point).
    pub fn poly_bezier(&mut self, pts: &[P], to: bool) {
        if !self.spend(pts.len()) {
            return;
        }
        let mut path = self.new_path();
        let rest = if to {
            let c = self.dc.pos;
            path.segments.push(Segment::Move(self.pt(c.0, c.1)));
            pts
        } else {
            let Some((first, rest)) = pts.split_first() else {
                return;
            };
            path.segments.push(Segment::Move(self.pt(first.0, first.1)));
            self.fig_start = *first;
            rest
        };
        for c in rest.chunks_exact(3) {
            path.segments.push(Segment::Cubic(
                self.pt(c[0].0, c[0].1),
                self.pt(c[1].0, c[1].1),
                self.pt(c[2].0, c[2].1),
            ));
        }
        self.shape(path, false, true, to);
        let used = rest.len() / 3 * 3;
        if let Some(last) = rest[..used].last() {
            self.dc.pos = *last;
        }
    }

    /// `PolyDraw`: each point has a type, 6 move, 2 line, 4 bezier, with bit 1 closing the figure.
    pub fn poly_draw(&mut self, pts: &[P], types: &[u8]) {
        if !self.spend(pts.len()) {
            return;
        }
        let mut path = self.new_path();
        let mut at = self.dc.pos;
        let mut start = at;
        // always starts from the current point, so `shape` can drop that move inside a path
        let mut open = false;
        let mut i = 0;
        while i < pts.len().min(types.len()) {
            let kind = types[i] & !1;
            let (x, y) = pts[i];
            match kind {
                6 => {
                    path.segments.push(Segment::Move(self.pt(x, y)));
                    at = (x, y);
                    start = at;
                    open = true;
                }
                2 => {
                    if !open {
                        path.segments.push(Segment::Move(self.pt(at.0, at.1)));
                    }
                    path.segments.push(Segment::Line(self.pt(x, y)));
                    at = (x, y);
                    open = true;
                }
                4 if i + 2 < pts.len().min(types.len()) => {
                    if !open {
                        path.segments.push(Segment::Move(self.pt(at.0, at.1)));
                    }
                    path.segments.push(Segment::Cubic(
                        self.pt(x, y),
                        self.pt(pts[i + 1].0, pts[i + 1].1),
                        self.pt(pts[i + 2].0, pts[i + 2].1),
                    ));
                    at = pts[i + 2];
                    open = true;
                    i += 2;
                }
                _ => {}
            }
            if types[i] & 1 != 0 && open {
                path.segments.push(Segment::Close);
                at = start;
                open = false;
            }
            i += 1;
        }
        let from_here = types.first().is_none_or(|t| t & !1 != 6);
        self.shape(path, false, true, from_here);
        self.dc.pos = at;
    }

    pub fn rectangle(&mut self, l: i32, t: i32, r: i32, b: i32) {
        let path = self.rect_path(f64::from(l), f64::from(t), f64::from(r), f64::from(b));
        self.shape(path, true, true, false);
    }

    pub(super) fn rect_path(&self, l: f64, t: f64, r: f64, b: f64) -> Path {
        let mut path = self.new_path();
        for (i, (x, y)) in [(l, t), (r, t), (r, b), (l, b)].into_iter().enumerate() {
            let p = self.pt(x, y);
            path.segments.push(if i == 0 {
                Segment::Move(p)
            } else {
                Segment::Line(p)
            });
        }
        path.segments.push(Segment::Close);
        path
    }

    pub fn round_rect(&mut self, l: i32, t: i32, r: i32, b: i32, cw: i32, ch: i32) {
        let (l, r) = (f64::from(l.min(r)), f64::from(l.max(r)));
        let (t, b) = (f64::from(t.min(b)), f64::from(t.max(b)));
        let rx = (f64::from(cw).abs() / 2.0).min((r - l) / 2.0);
        let ry = (f64::from(ch).abs() / 2.0).min((b - t) / 2.0);
        if rx <= 0.0 || ry <= 0.0 {
            let path = self.rect_path(l, t, r, b);
            self.shape(path, true, true, false);
            return;
        }
        let mut path = self.new_path();
        // corners clockwise on screen from the top left, each a quarter arc
        let corners = [
            ((l + rx, t + ry), 2.0 * FRAC_PI_2),
            ((r - rx, t + ry), 3.0 * FRAC_PI_2),
            ((r - rx, b - ry), 0.0),
            ((l + rx, b - ry), FRAC_PI_2),
        ];
        for (i, (c, a0)) in corners.into_iter().enumerate() {
            let lead = if i == 0 { Lead::Move } else { Lead::Line };
            self.arc_segments(&mut path.segments, c, (rx, ry), a0, FRAC_PI_2, lead);
        }
        path.segments.push(Segment::Close);
        self.shape(path, true, true, false);
    }

    pub fn ellipse(&mut self, l: i32, t: i32, r: i32, b: i32) {
        let (cx, cy) = (
            (f64::from(l) + f64::from(r)) / 2.0,
            (f64::from(t) + f64::from(b)) / 2.0,
        );
        let (rx, ry) = (
            (f64::from(r) - f64::from(l)).abs() / 2.0,
            (f64::from(b) - f64::from(t)).abs() / 2.0,
        );
        let mut path = self.new_path();
        self.arc_segments(&mut path.segments, (cx, cy), (rx, ry), 0.0, TAU, Lead::Move);
        path.segments.push(Segment::Close);
        self.shape(path, true, true, false);
    }

    /// Appends a circular-arc approximation of the ellipse piece from angle `a0` for `sweep`
    /// radians, cubics of at most a quarter turn each, all in logical units.
    fn arc_segments(&self, out: &mut Vec<Segment>, c: P, r: P, a0: f64, sweep: f64, lead: Lead) {
        let at = |a: f64| (c.0 + r.0 * m::cos(a), c.1 + r.1 * m::sin(a));
        let d = |a: f64| (-r.0 * m::sin(a), r.1 * m::cos(a));
        let start = at(a0);
        let s = self.pt(start.0, start.1);
        out.push(if lead == Lead::Move {
            Segment::Move(s)
        } else {
            Segment::Line(s)
        });
        let pieces = m::ceil(sweep.abs() / FRAC_PI_2 - 1e-9).max(1.0) as usize;
        let step = sweep / pieces as f64;
        let k = 4.0 / 3.0 * m::tan(step / 4.0);
        for i in 0..pieces {
            let (p0, p1) = (a0 + step * i as f64, a0 + step * (i + 1) as f64);
            let (q0, q1, d0, d1) = (at(p0), at(p1), d(p0), d(p1));
            out.push(Segment::Cubic(
                self.pt(q0.0 + k * d0.0, q0.1 + k * d0.1),
                self.pt(q1.0 - k * d1.0, q1.1 - k * d1.1),
                self.pt(q1.0, q1.1),
            ));
        }
    }

    /// The start angle and signed sweep of an arc from `s` to `e` around the ellipse in `rect`.
    fn arc_angles(&self, rect: [i32; 4], s: P, e: P) -> Option<(P, P, f64, f64)> {
        let c = (
            (f64::from(rect[0]) + f64::from(rect[2])) / 2.0,
            (f64::from(rect[1]) + f64::from(rect[3])) / 2.0,
        );
        let r = (
            (f64::from(rect[2]) - f64::from(rect[0])).abs() / 2.0,
            (f64::from(rect[3]) - f64::from(rect[1])).abs() / 2.0,
        );
        if r.0 <= 0.0 || r.1 <= 0.0 {
            return None;
        }
        let a0 = m::atan2((s.1 - c.1) / r.1, (s.0 - c.0) / r.0);
        let a1 = m::atan2((e.1 - c.1) / r.1, (e.0 - c.0) / r.0);
        // parameter growth is clockwise on screen when the map keeps handedness
        let clockwise_grows = self.full.det() > 0.0;
        let want_positive = self.dc.arc_ccw != clockwise_grows;
        let mut sweep = a1 - a0;
        if want_positive {
            while sweep <= 0.0 {
                sweep += TAU;
            }
            while sweep > TAU {
                sweep -= TAU;
            }
        } else {
            while sweep >= 0.0 {
                sweep -= TAU;
            }
            while sweep < -TAU {
                sweep += TAU;
            }
        }
        Some((c, r, a0, sweep))
    }

    /// `Arc` (0), `Chord` (1), `Pie` (2) and `ArcTo` (3).
    pub fn arc(&mut self, kind: u32, rect: [i32; 4], s: P, e: P) {
        let Some((c, r, a0, sweep)) = self.arc_angles(rect, s, e) else {
            return;
        };
        let mut path = self.new_path();
        let to = kind == 3;
        if to {
            let p = self.dc.pos;
            path.segments.push(Segment::Move(self.pt(p.0, p.1)));
        }
        let lead = if to { Lead::Line } else { Lead::Move };
        if kind == 2 {
            path.segments.push(Segment::Move(self.pt(c.0, c.1)));
            self.arc_segments(&mut path.segments, c, r, a0, sweep, Lead::Line);
            path.segments.push(Segment::Close);
        } else {
            self.arc_segments(&mut path.segments, c, r, a0, sweep, lead);
            if kind == 1 {
                path.segments.push(Segment::Close);
            }
        }
        let closed = kind == 1 || kind == 2;
        self.shape(path, closed, true, to);
        if to {
            let end = a0 + sweep;
            self.dc.pos = (c.0 + r.0 * m::cos(end), c.1 + r.1 * m::sin(end));
        }
    }

    /// `AngleArc`: a line to the arc start, then the arc, angles in degrees.
    pub fn angle_arc(&mut self, cx: i32, cy: i32, radius: u32, start: f32, sweep: f32) {
        let c = (f64::from(cx), f64::from(cy));
        let r = (f64::from(radius), f64::from(radius));
        if !start.is_finite() || !sweep.is_finite() {
            return;
        }
        let a0 = -f64::from(start).to_radians();
        let mut sw = -f64::from(sweep).to_radians();
        // turns after the first run over the same circle: keep one and the rest
        if sw.abs() > TAU {
            sw = TAU.copysign(sw) + sw % TAU;
        }
        let p = self.dc.pos;
        let mut path = self.new_path();
        path.segments.push(Segment::Move(self.pt(p.0, p.1)));
        self.arc_segments(&mut path.segments, c, r, a0, sw, Lead::Line);
        self.shape(path, false, true, true);
        let end = a0 + sw;
        self.dc.pos = (c.0 + r.0 * m::cos(end), c.1 + r.1 * m::sin(end));
    }

    pub fn set_pixel(&mut self, x: i32, y: i32, color: Rgba) {
        if self.bracket.is_some() || !self.spend(4) {
            return;
        }
        let path = self.rect_path(
            f64::from(x),
            f64::from(y),
            f64::from(x) + 1.0,
            f64::from(y) + 1.0,
        );
        self.sync_clip();
        self.fill_target(&path, &Paint::Solid(color));
    }

    // ---- paths ----

    pub fn begin_path(&mut self) {
        self.bracket = Some(self.new_path());
        self.finished = None;
        self.fig_open = false;
    }

    pub fn end_path(&mut self) {
        if let Some(path) = self.bracket.take() {
            self.finished = Some(path);
        }
    }

    pub fn abort_path(&mut self) {
        self.bracket = None;
        self.finished = None;
    }

    /// Takes the finished path, which every use of it spends.
    fn take_path(&mut self) -> Option<Path> {
        let mut path = self.finished.take()?;
        path.fill_rule = self.new_path().fill_rule;
        Some(path)
    }

    /// `FillPath`, `StrokePath` and `StrokeAndFillPath`.
    pub fn use_path(&mut self, fill: bool, stroke: bool) {
        let Some(path) = self.take_path() else {
            return;
        };
        if self.dc.rop2 == 11 {
            return;
        }
        let mut closed = path.clone();
        close_open_figures(&mut closed);
        self.sync_clip();
        if fill {
            self.fill_brush(&closed);
        }
        if stroke {
            self.stroke_pen(if fill { &closed } else { &path });
        }
    }

    // ---- clipping ----

    /// A rectangle's outline in output pixels, wound the same way every time.
    pub(super) fn clip_rect_path(&self, r: [i32; 4]) -> Path {
        let mut path = self.rect_path(
            f64::from(r[0]),
            f64::from(r[1]),
            f64::from(r[2]),
            f64::from(r[3]),
        );
        path.fill_rule = FillRule::NonZero;
        path
    }

    pub(super) fn complement(path: &Path) -> Path {
        let far = |x: f32, y: f32| Point::new(x, y);
        let mut out = Path {
            segments: alloc::vec![
                Segment::Move(far(-FAR, -FAR)),
                Segment::Line(far(FAR, -FAR)),
                Segment::Line(far(FAR, FAR)),
                Segment::Line(far(-FAR, FAR)),
                Segment::Close,
            ],
            fill_rule: FillRule::EvenOdd,
        };
        out.segments.extend_from_slice(&path.segments);
        out
    }

    pub(super) fn push_clip(&mut self, path: Path) {
        if self.dc.clip.len() < 256 {
            Rc::make_mut(&mut self.dc.clip).push(path);
        }
        self.clip_dirty = true;
    }

    pub fn intersect_clip_rect(&mut self, r: [i32; 4]) {
        let path = self.clip_rect_path(r);
        self.push_clip(path);
    }

    pub fn exclude_clip_rect(&mut self, r: [i32; 4]) {
        let path = Self::complement(&self.clip_rect_path(r));
        self.push_clip(path);
    }

    pub fn offset_clip(&mut self, dx: i32, dy: i32) {
        let (ox, oy) = self.full.apply_vec(f64::from(dx), f64::from(dy));
        self.shift_clip(ox, oy);
    }

    /// Moves the clip by `ox`, `oy` output pixels.
    pub(super) fn shift_clip(&mut self, ox: f64, oy: f64) {
        let (ox, oy) = (ox as f32, oy as f32);
        let mut clip = (*self.dc.clip).clone();
        for path in &mut clip {
            for s in &mut path.segments {
                let mv = |p: &mut Point| {
                    p.x += ox;
                    p.y += oy;
                };
                match s {
                    Segment::Move(p) | Segment::Line(p) => mv(p),
                    Segment::Cubic(a, b, c) => {
                        mv(a);
                        mv(b);
                        mv(c);
                    }
                    Segment::Close => {}
                }
            }
        }
        self.dc.clip = Rc::new(clip);
        self.clip_dirty = true;
    }

    /// Combines `path` into the clip: `mode` is 1 and, 2 or, 3 xor, 4 diff, 5 copy.
    pub fn combine_clip(&mut self, mode: u32, path: Path) {
        match mode {
            1 => self.push_clip(path),
            4 => self.push_clip(Self::complement(&path)),
            5 => {
                self.dc.clip = Rc::new(Vec::new());
                self.push_clip(path);
            }
            // union and xor with what is clipped already: the new shape alone is the closest
            2 | 3 if !self.dc.clip.is_empty() => {
                self.dc.clip = Rc::new(Vec::new());
                self.push_clip(path);
            }
            _ => {}
        }
    }

    pub fn reset_clip(&mut self) {
        self.dc.clip = Rc::new(Vec::new());
        self.clip_dirty = true;
    }

    pub fn select_clip_path(&mut self, mode: u32) {
        let Some(mut path) = self.take_path() else {
            return;
        };
        close_open_figures(&mut path);
        self.combine_clip(mode, path);
    }

    /// The device-space outline of a region's rectangles, which never overlap, so one winding.
    pub fn region_path(&self, rects: &[[i32; 4]]) -> Path {
        let mut path = Path {
            segments: Vec::new(),
            fill_rule: FillRule::NonZero,
        };
        for r in rects {
            let one = self.clip_rect_path(*r);
            path.segments.extend_from_slice(&one.segments);
        }
        path
    }

    pub fn select_clip_region(&mut self, mode: u32, region: Option<&Rects>) {
        match region {
            Some(rects) => {
                if !self.spend(rects.len() * 5) {
                    return;
                }
                let path = self.region_path(rects);
                self.combine_clip(mode, path);
            }
            None if mode == 5 => self.reset_clip(),
            None => {}
        }
    }

    pub fn fill_region(&mut self, rects: &[[i32; 4]], brush: Option<Brush>) {
        if !self.spend(rects.len() * 5) {
            return;
        }
        let path = self.region_path(rects);
        let saved = replace(&mut self.dc.brush, brush.unwrap_or(Brush::Null));
        self.sync_clip();
        self.fill_brush(&path);
        self.dc.brush = saved;
    }

    pub fn frame_region(&mut self, rects: &[[i32; 4]], brush: Brush, w: i32, h: i32) {
        // the outline of the region drawn as a line of the frame's width
        let path = self.region_path(rects);
        let colour = match brush {
            Brush::Solid(c) | Brush::Hatch { color: c, .. } => c,
            _ => return,
        };
        let width = (f64::from(w.max(h).max(1)) * self.full.scale()).max(1.0);
        let mut stroke = Stroke {
            width: width as f32,
            color: colour,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 10.0,
            dash: Vec::new(),
        };
        stroke.width = stroke.width.max(1.0);
        self.sync_clip();
        self.stroke_target(&path, &stroke);
    }
}

fn close_open_figures(path: &mut Path) {
    let mut out = Vec::with_capacity(path.segments.len() + 4);
    let mut open = false;
    for s in &path.segments {
        match s {
            Segment::Move(_) => {
                if open {
                    out.push(Segment::Close);
                }
                open = true;
            }
            Segment::Close => open = false,
            _ => {}
        }
        out.push(*s);
    }
    if open {
        out.push(Segment::Close);
    }
    path.segments = out;
}

/// An 8 by 8 RGBA tile of the GDI hatch `style`, line pixels in `color`, the rest clear.
fn hatch_tile(style: u32, color: Rgba) -> Vec<u8> {
    let mut tile = alloc::vec![0u8; 8 * 8 * 4];
    for y in 0..8usize {
        for x in 0..8usize {
            let on = match style {
                0 => y == 3,
                1 => x == 3,
                2 => x == y,
                3 => x + y == 7,
                4 => x == 3 || y == 3,
                5 => x == y || x + y == 7,
                _ => false,
            };
            if on {
                tile[(y * 8 + x) * 4..][..4].copy_from_slice(&color);
            }
        }
    }
    tile
}
