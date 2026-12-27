use super::point::Point;
use crate::math::{atan2, ceil, sin_cos, sqrt, tan};
use crate::numeric::f32_to_usize_clamped;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::{FRAC_PI_2, PI, TAU};

/// An SVG elliptical arc: radii, rotation, and the two flags that pick one of four arcs.
///
/// ```
/// use aurea_raster::geometry::arc::Arc;
/// use aurea_raster::geometry::point::Point;
///
/// let arc = Arc { radii: (10.0, 10.0), rotation: 0.0, large: false, sweep: true };
/// let quarter = arc.cubics(Point::new(10.0, 0.0), Point::new(0.0, 10.0));
/// assert_eq!(quarter.len(), 1);
/// ```
#[derive(Debug)]
pub struct Arc {
    /// Horizontal and vertical radii. Negative values count as positive. Radii too small to
    /// reach `to` are scaled up.
    pub radii: (f32, f32),
    /// Radians.
    pub rotation: f32,
    /// Whether the arc spans more than half the ellipse.
    pub large: bool,
    /// Whether the arc turns clockwise on screen, as SVG's sweep flag.
    pub sweep: bool,
}

impl Arc {
    /// Cubic segments from `from` to `to`, as (control, control, end). Splits the arc into
    /// pieces of a quarter turn or less. A zero radius or equal ends give one straight cubic.
    pub fn cubics(&self, from: Point, to: Point) -> Vec<(Point, Point, Point)> {
        let (mut rx, mut ry) = (self.radii.0.abs(), self.radii.1.abs());
        if rx == 0.0 || ry == 0.0 || (from.x == to.x && from.y == to.y) {
            return vec![(from, to, to)];
        }
        let (sin, cos) = sin_cos(self.rotation);
        let (dx, dy) = ((from.x - to.x) / 2.0, (from.y - to.y) / 2.0);
        let (x1, y1) = (cos * dx + sin * dy, -sin * dx + cos * dy);
        let grow = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
        if grow > 1.0 {
            rx *= sqrt(grow);
            ry *= sqrt(grow);
        }
        let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
        let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
        let mut k = sqrt((num / den).max(0.0));
        if self.large == self.sweep {
            k = -k;
        }
        let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
        let cx = cos * cx1 - sin * cy1 + (from.x + to.x) / 2.0;
        let cy = sin * cx1 + cos * cy1 + (from.y + to.y) / 2.0;
        let angle = |ux: f32, uy: f32| atan2(uy, ux);
        let theta = angle((x1 - cx1) / rx, (y1 - cy1) / ry);
        let mut delta = angle((-x1 - cx1) / rx, (-y1 - cy1) / ry) - theta;
        if self.sweep && delta < 0.0 {
            delta += TAU;
        } else if !self.sweep && delta > 0.0 {
            delta -= TAU;
        }
        let pieces = ceil(delta.abs() / FRAC_PI_2 - 1e-3).max(1.0);
        let step = delta / pieces;
        let arm = 4.0 / 3.0 * tan(step / 4.0);
        let on = |t: f32| {
            let (s, c) = sin_cos(t);
            (rx * c, ry * s)
        };
        let place = |(x, y): (f32, f32)| Point::new(cos * x - sin * y + cx, sin * x + cos * y + cy);
        let count = f32_to_usize_clamped(pieces);
        let mut out = Vec::with_capacity(count);
        let mut t = theta;
        for i in 0..count {
            let t2 = t + step;
            let (a, b) = (on(t), on(t2));
            let (sa, ca) = sin_cos(t);
            let (sb, cb) = sin_cos(t2);
            let c1 = (a.0 - arm * rx * sa, a.1 + arm * ry * ca);
            let c2 = (b.0 + arm * rx * sb, b.1 - arm * ry * cb);
            let end = if i + 1 == count { to } else { place(b) };
            out.push((place(c1), place(c2), end));
            t = t2;
        }
        debug_assert!(delta.abs() <= TAU + PI);
        out
    }
}
