//! The GDI device context a metafile runs on: transforms, objects and the saved-DC stack.

use super::target::{Cap, Join, Path, Rgba};
use crate::Image;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use aurea_raster::math::double as m;

/// A 2D affine map: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Xform {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Xform {
    pub const ID: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    /// Where `(x, y)` goes when only the linear part acts: a direction, not a place.
    pub fn apply_vec(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }

    /// The map that does `self` first, then `next`.
    pub fn then(&self, next: &Self) -> Self {
        Self {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            e: next.a * self.e + next.c * self.f + next.e,
            f: next.b * self.e + next.d * self.f + next.f,
        }
    }

    pub fn det(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    /// Length of the image of a unit step along x.
    pub fn scale_x(&self) -> f64 {
        m::hypot(self.a, self.b)
    }

    /// Length of the image of a unit step along y.
    pub fn scale_y(&self) -> f64 {
        m::hypot(self.c, self.d)
    }

    /// The mean scale: what a line width grows by.
    pub fn scale(&self) -> f64 {
        m::sqrt(self.det().abs())
    }
}

pub(crate) const MM_TEXT: u32 = 1;
pub(crate) const MM_ISOTROPIC: u32 = 7;
pub(crate) const MM_ANISOTROPIC: u32 = 8;

/// A pen as created, in logical units.
#[derive(Clone, Debug)]
pub(crate) struct Pen {
    pub style: u32,
    pub width: f64,
    pub color: Rgba,
    pub cosmetic: bool,
    pub cap: Cap,
    pub join: Join,
    pub dashes: Rc<[f64]>,
}

impl Pen {
    pub fn solid(color: Rgba) -> Self {
        Self {
            style: 0,
            width: 0.0,
            color,
            cosmetic: true,
            cap: Cap::Round,
            join: Join::Round,
            dashes: Rc::default(),
        }
    }

    pub fn null() -> Self {
        Self {
            style: 5,
            ..Self::solid([0; 4])
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Brush {
    Null,
    Solid(Rgba),
    Hatch { style: u32, color: Rgba },
    Pattern(Rc<Image>),
}

#[derive(Clone, Debug)]
pub(crate) struct FontSpec {
    pub face: String,
    /// Signed as stored: negative is the em height, positive the cell height.
    pub height: i32,
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    /// Tenths of a degree counter-clockwise.
    pub escapement: i32,
}

impl FontSpec {
    pub fn stock(weight: u16) -> Self {
        Self {
            face: String::new(),
            height: -12,
            weight,
            italic: false,
            underline: false,
            strikeout: false,
            escapement: 0,
        }
    }
}

/// A region as the rectangles it is made of, left, top, right, bottom.
pub(crate) type Rects = Rc<Vec<[i32; 4]>>;

#[derive(Clone, Debug)]
pub(crate) enum Object {
    Pen(Pen),
    Brush(Brush),
    Font(FontSpec),
    Region(Rects),
    /// Palettes, colour spaces and anything else a selection cannot use.
    Other,
}

/// What `SaveDC` keeps.
#[derive(Clone, Debug)]
pub(crate) struct Dc {
    pub pen: Pen,
    pub brush: Brush,
    pub font: FontSpec,
    pub text_color: Rgba,
    pub bk_color: Rgba,
    pub opaque_bk: bool,
    pub rop2: u32,
    pub winding: bool,
    pub text_align: u32,
    pub map_mode: u32,
    pub win_org: (f64, f64),
    pub win_ext: (f64, f64),
    pub vp_org: (f64, f64),
    pub vp_ext: (f64, f64),
    pub world: Xform,
    pub clip: Rc<Vec<Path>>,
    pub pos: (f64, f64),
    pub arc_ccw: bool,
    pub miter_limit: f64,
    pub brush_org: (f64, f64),
    pub stretch_mode: u32,
}

impl Dc {
    pub fn new() -> Self {
        Self {
            pen: Pen::solid([0, 0, 0, 255]),
            brush: Brush::Solid([255, 255, 255, 255]),
            font: FontSpec::stock(400),
            text_color: [0, 0, 0, 255],
            bk_color: [255, 255, 255, 255],
            opaque_bk: true,
            rop2: 13,
            winding: false,
            text_align: 0,
            map_mode: MM_TEXT,
            win_org: (0.0, 0.0),
            win_ext: (1.0, 1.0),
            vp_org: (0.0, 0.0),
            vp_ext: (1.0, 1.0),
            world: Xform::ID,
            clip: Rc::new(Vec::new()),
            pos: (0.0, 0.0),
            arc_ccw: true,
            miter_limit: 10.0,
            brush_org: (0.0, 0.0),
            stretch_mode: 1,
        }
    }

    /// The map from logical to device units, with `ppmm` device pixels to the millimetre across and
    /// down for the fixed map modes.
    pub fn page_to_device(&self, ppmm: (f64, f64)) -> Xform {
        let fixed = |unit_mm: f64| (unit_mm * ppmm.0, -unit_mm * ppmm.1);
        let (sx, sy) = match self.map_mode {
            2 => fixed(0.1),
            3 => fixed(0.01),
            4 => fixed(0.254),
            5 => fixed(0.0254),
            6 => fixed(25.4 / 1440.0),
            MM_ISOTROPIC | MM_ANISOTROPIC => (
                ratio(self.vp_ext.0, self.win_ext.0),
                ratio(self.vp_ext.1, self.win_ext.1),
            ),
            _ => (1.0, 1.0),
        };
        Xform {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            e: self.vp_org.0 - self.win_org.0 * sx,
            f: self.vp_org.1 - self.win_org.1 * sy,
        }
    }

    /// Keeps equal units on both axes in isotropic mode, shrinking the viewport to fit.
    pub fn fit_isotropic(&mut self) {
        if self.map_mode != MM_ISOTROPIC {
            return;
        }
        let ax = ratio(self.vp_ext.0, self.win_ext.0).abs();
        let ay = ratio(self.vp_ext.1, self.win_ext.1).abs();
        if ax > ay {
            self.vp_ext.0 = self.vp_ext.0.signum() * self.win_ext.0.abs() * ay;
        } else {
            self.vp_ext.1 = self.vp_ext.1.signum() * self.win_ext.1.abs() * ax;
        }
    }
}

fn ratio(num: f64, den: f64) -> f64 {
    if den == 0.0 { 1.0 } else { num / den }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn then_applies_self_first() {
        let shift = Xform {
            e: 10.0,
            ..Xform::ID
        };
        let double = Xform {
            a: 2.0,
            d: 2.0,
            ..Xform::ID
        };
        assert_eq!(shift.then(&double).apply(1.0, 1.0), (22.0, 2.0));
        assert_eq!(double.then(&shift).apply(1.0, 1.0), (12.0, 2.0));
    }

    #[test]
    fn isotropic_shrinks_the_longer_viewport_side() {
        let mut dc = Dc::new();
        dc.map_mode = MM_ISOTROPIC;
        dc.win_ext = (100.0, 100.0);
        dc.vp_ext = (400.0, 200.0);
        dc.fit_isotropic();
        assert_eq!(dc.vp_ext, (200.0, 200.0));
    }

    #[test]
    fn a_saved_state_shares_the_dash_list() {
        let mut dc = Dc::new();
        dc.pen.dashes = Rc::from([1.0, 2.0, 3.0]);
        let saved = dc.clone();
        assert!(Rc::ptr_eq(&dc.pen.dashes, &saved.pen.dashes));
    }

    #[test]
    fn lometric_flips_y() {
        let mut dc = Dc::new();
        dc.map_mode = 2;
        let map = dc.page_to_device((10.0, 10.0));
        assert_eq!(map.apply(10.0, 10.0), (10.0, -10.0));
    }
}
