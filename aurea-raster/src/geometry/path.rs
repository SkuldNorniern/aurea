use super::arc::Arc;
use super::point::Point;
use super::rect::Rect;
use crate::math::{ceil, cos, rem_euclid, sin, tan};
use alloc::vec::Vec;
use core::f32::consts::{FRAC_PI_2, TAU};

/// One step of a path. Curves take their control points first, then the end point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    /// Starts a new contour at a point.
    MoveTo(Point),
    /// A straight line to a point.
    LineTo(Point),
    /// A quadratic curve with control point `c`, to `end`: `QuadTo(c, end)`.
    QuadTo(Point, Point),
    /// A cubic curve with controls `c1` and `c2`, to `end`: `CubicTo(c1, c2, end)`.
    CubicTo(Point, Point, Point),
    /// Closes the contour with a line back to its start.
    Close,
}

impl PathCommand {
    /// Whether all its points are finite numbers. Drawing skips a command where they are not.
    pub fn is_finite(self) -> bool {
        let finite = |p: Point| p.x.is_finite() && p.y.is_finite();
        match self {
            Self::MoveTo(p) | Self::LineTo(p) => finite(p),
            Self::QuadTo(c, p) => finite(c) && finite(p),
            Self::CubicTo(c1, c2, p) => finite(c1) && finite(c2) && finite(p),
            Self::Close => true,
        }
    }

    /// The command as it is drawn: none when a point of it is not finite, and with points further
    /// out than can be told apart brought in.
    #[inline]
    pub(crate) fn drawn(self) -> Option<Self> {
        const FARTHEST: f32 = 1e9;
        // false for one that is not a number too
        let is_near = |p: Point| p.x.abs() <= FARTHEST && p.y.abs() <= FARTHEST;
        let all_near = match self {
            Self::MoveTo(p) | Self::LineTo(p) => is_near(p),
            Self::QuadTo(c, p) => is_near(c) && is_near(p),
            Self::CubicTo(c1, c2, p) => is_near(c1) && is_near(c2) && is_near(p),
            Self::Close => true,
        };
        if all_near {
            return Some(self);
        }
        let near = |p: Point| {
            Point::new(
                p.x.clamp(-FARTHEST, FARTHEST),
                p.y.clamp(-FARTHEST, FARTHEST),
            )
        };
        self.is_finite().then(|| match self {
            Self::MoveTo(p) => Self::MoveTo(near(p)),
            Self::LineTo(p) => Self::LineTo(near(p)),
            Self::QuadTo(c, p) => Self::QuadTo(near(c), near(p)),
            Self::CubicTo(c1, c2, p) => Self::CubicTo(near(c1), near(c2), near(p)),
            Self::Close => Self::Close,
        })
    }
}

/// Which points a path's outline encloses when its contours overlap.
///
/// ```
/// use aurea_raster::geometry::path::{FillRule, Path};
///
/// assert_eq!(Path::new().fill_rule, FillRule::NonZero);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FillRule {
    /// Inside where the contours wind around a point a nonzero number of times: a contour wound the
    /// other way cuts a hole.
    #[default]
    NonZero,
    /// Inside where an odd number of contours cross on the way out.
    EvenOdd,
}

/// A shape as a list of [`PathCommand`]s.
///
/// Build it with the methods, or push commands yourself. Fill it with
/// [`crate::raster::fill::fill_path`] or stroke it with a [`crate::paint::Paint`].
///
/// ```
/// use aurea_raster::geometry::path::{Path, PathCommand};
/// use aurea_raster::geometry::point::Point;
///
/// let mut path = Path::new();
/// path.commands.push(PathCommand::MoveTo(Point::new(0.0, 0.0)));
/// path.commands.push(PathCommand::LineTo(Point::new(10.0, 0.0)));
/// path.commands.push(PathCommand::LineTo(Point::new(10.0, 10.0)));
/// path.commands.push(PathCommand::Close);
/// assert_eq!(path.current_point(), Some(Point::new(0.0, 0.0)));
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct Path {
    /// Commands in order.
    pub commands: Vec<PathCommand>,
    /// Rule for filling self-intersecting shapes.
    pub fill_rule: FillRule,
}

impl Path {
    /// Where the next command starts from: the last point, or the start of the shape a `Close` just
    /// closed.
    pub fn current_point(&self) -> Option<Point> {
        let mut start = None;
        let mut at = None;
        for command in &self.commands {
            match *command {
                PathCommand::MoveTo(p) => {
                    start = Some(p);
                    at = Some(p);
                }
                PathCommand::LineTo(p)
                | PathCommand::QuadTo(_, p)
                | PathCommand::CubicTo(_, _, p) => {
                    at = Some(p);
                }
                PathCommand::Close => at = start,
            }
        }
        at
    }

    /// An elliptical arc to `to`, as SVG's `A` command: `radii`, the ellipse turned by `rotation`
    /// radians, and which of the four arcs. Drawn as cubics from the current point. With no
    /// current point it starts at `(0, 0)`.
    ///
    /// ```
    /// use aurea_raster::geometry::path::Path;
    /// use aurea_raster::geometry::point::Point;
    ///
    /// let mut path = Path::new();
    /// path.arc_to((10.0, 10.0), 0.0, (false, true), Point::new(20.0, 0.0));
    /// assert!(path.current_point().unwrap().distance_to(Point::new(20.0, 0.0)) < 1e-3);
    /// ```
    pub fn arc_to(
        &mut self,
        radii: (f32, f32),
        rotation: f32,
        (large, sweep): (bool, bool),
        to: Point,
    ) {
        let from = self.current_point().unwrap_or_else(|| {
            self.commands
                .push(PathCommand::MoveTo(Point::new(0.0, 0.0)));
            Point::new(0.0, 0.0)
        });
        let arc = Arc {
            radii,
            rotation,
            large,
            sweep,
        };
        for (c1, c2, end) in arc.cubics(from, to) {
            self.commands.push(PathCommand::CubicTo(c1, c2, end));
        }
    }

    /// A circular arc around `center` from angle `start` to `end` (radians, clockwise on screen, as
    /// y grows down), going the other way when `counter_clockwise`.
    ///
    /// ```
    /// use aurea_raster::geometry::path::Path;
    /// use aurea_raster::geometry::point::Point;
    /// use std::f32::consts::FRAC_PI_2;
    ///
    /// let mut path = Path::new();
    /// path.arc(Point::new(0.0, 0.0), 10.0, (0.0, FRAC_PI_2), false);
    /// assert!(path.current_point().unwrap().distance_to(Point::new(0.0, 10.0)) < 1e-3);
    /// ```
    pub fn arc(
        &mut self,
        center: Point,
        radius: f32,
        (start, end): (f32, f32),
        counter_clockwise: bool,
    ) {
        let point = |angle: f32| {
            Point::new(
                center.x + radius * cos(angle),
                center.y + radius * sin(angle),
            )
        };
        let first = point(start);
        match self.current_point() {
            None => self.commands.push(PathCommand::MoveTo(first)),
            Some(at) if (at.x - first.x).abs() > 1e-4 || (at.y - first.y).abs() > 1e-4 => {
                self.commands.push(PathCommand::LineTo(first));
            }
            Some(_) => {}
        }
        let sweep = arc_sweep(start, end, counter_clockwise);
        let segments = ceil(sweep.abs() / FRAC_PI_2).max(1.0);
        let step = sweep / segments;
        let k = 4.0 / 3.0 * tan(step / 4.0) * radius;
        let mut angle = start;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        for _ in 0..segments as u32 {
            let next = angle + step;
            let (a, b) = (point(angle), point(next));
            let c1 = Point::new(a.x - k * sin(angle), a.y + k * cos(angle));
            let c2 = Point::new(b.x + k * sin(next), b.y - k * cos(next));
            self.commands.push(PathCommand::CubicTo(c1, c2, b));
            angle = next;
        }
    }

    /// The smallest rect holding every point and control point. A curve can bulge past it, so
    /// it can be larger than the drawn shape. `None` for a path with no points.
    pub fn bounds(&self) -> Option<Rect> {
        let mut points = self.commands.iter().flat_map(|command| match *command {
            PathCommand::MoveTo(p) | PathCommand::LineTo(p) => [Some(p), None, None],
            PathCommand::QuadTo(a, p) => [Some(a), Some(p), None],
            PathCommand::CubicTo(a, b, p) => [Some(a), Some(b), Some(p)],
            PathCommand::Close => [None, None, None],
        });
        let first = points.by_ref().flatten().next()?;
        let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
        for p in points.flatten() {
            (x0, y0) = (x0.min(p.x), y0.min(p.y));
            (x1, y1) = (x1.max(p.x), y1.max(p.y));
        }
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// An empty path with the non-zero fill rule.
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            fill_rule: FillRule::NonZero,
        }
    }

    /// The outline of `rect` with corners of `radius`, kept to half the shorter side, as four cubic
    /// arcs.
    ///
    /// ```
    /// use aurea_raster::geometry::path::Path;
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let outline = Path::rounded_rect(Rect::new(0.0, 0.0, 40.0, 20.0), 4.0);
    /// assert_eq!(outline.bounds(), Some(Rect::new(0.0, 0.0, 40.0, 20.0)));
    /// ```
    pub fn rounded_rect(rect: Rect, radius: f32) -> Self {
        let mut path = Self {
            commands: Vec::with_capacity(10),
            fill_rule: FillRule::NonZero,
        };
        path.push_rounded_rect(rect, radius);
        path
    }

    /// Appends [`Path::rounded_rect`]'s outline to this path. Clear `commands` first to reuse
    /// the buffer for a new shape.
    ///
    /// ```
    /// use aurea_raster::geometry::path::Path;
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let mut path = Path::new();
    /// path.push_rounded_rect(Rect::new(0.0, 0.0, 40.0, 20.0), 4.0);
    /// path.push_rounded_rect(Rect::new(50.0, 0.0, 10.0, 10.0), 0.0);
    /// assert_eq!(path.bounds(), Some(Rect::new(0.0, 0.0, 60.0, 20.0)));
    /// ```
    pub fn push_rounded_rect(&mut self, rect: Rect, radius: f32) {
        let r = radius.min(rect.width / 2.0).min(rect.height / 2.0).max(0.0);
        let k = r * 0.552_284_8;
        let (x0, y0) = (rect.x, rect.y);
        let (x1, y1) = (rect.x + rect.width, rect.y + rect.height);
        let p = Point::new;
        self.commands.extend_from_slice(&[
            PathCommand::MoveTo(p(x0 + r, y0)),
            PathCommand::LineTo(p(x1 - r, y0)),
            PathCommand::CubicTo(p(x1 - r + k, y0), p(x1, y0 + r - k), p(x1, y0 + r)),
            PathCommand::LineTo(p(x1, y1 - r)),
            PathCommand::CubicTo(p(x1, y1 - r + k), p(x1 - r + k, y1), p(x1 - r, y1)),
            PathCommand::LineTo(p(x0 + r, y1)),
            PathCommand::CubicTo(p(x0 + r - k, y1), p(x0, y1 - r + k), p(x0, y1 - r)),
            PathCommand::LineTo(p(x0, y0 + r)),
            PathCommand::CubicTo(p(x0, y0 + r - k), p(x0 + r - k, y0), p(x0 + r, y0)),
            PathCommand::Close,
        ]);
    }
}

impl Default for Path {
    fn default() -> Self {
        Self::new()
    }
}

fn arc_sweep(start: f32, end: f32, counter_clockwise: bool) -> f32 {
    let raw = end - start;
    if raw.abs() >= TAU {
        return if counter_clockwise { -TAU } else { TAU };
    }
    let turn = rem_euclid(raw, TAU);
    if counter_clockwise {
        if turn == 0.0 { 0.0 } else { turn - TAU }
    } else {
        turn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::hypot;

    fn end(path: &Path) -> Point {
        path.current_point().expect("a point")
    }

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn bounds_hold_every_point() {
        assert_eq!(Path::new().bounds(), None);
        let path = Path::rounded_rect(Rect::new(10.0, 20.0, 30.0, 40.0), 5.0);
        assert_eq!(path.bounds(), Some(Rect::new(10.0, 20.0, 30.0, 40.0)));
    }

    #[test]
    fn a_quarter_circle_ends_where_it_should_and_stays_round() {
        let mut path = Path::new();
        path.arc(Point::new(0.0, 0.0), 10.0, (0.0, FRAC_PI_2), false);
        assert!(close(end(&path), Point::new(0.0, 10.0)), "{:?}", end(&path));
        let PathCommand::CubicTo(c1, c2, p) = path.commands[1] else {
            panic!("a cubic");
        };
        let start = Point::new(10.0, 0.0);
        let mid = Point::new(
            (start.x + 3.0 * c1.x + 3.0 * c2.x + p.x) / 8.0,
            (start.y + 3.0 * c1.y + 3.0 * c2.y + p.y) / 8.0,
        );
        assert!((hypot(mid.x, mid.y) - 10.0).abs() < 0.01, "{mid:?}");
    }

    #[test]
    fn a_counter_clockwise_arc_goes_the_short_way_round() {
        let mut path = Path::new();
        path.arc(Point::new(0.0, 0.0), 10.0, (0.0, FRAC_PI_2), true);
        assert!(close(end(&path), Point::new(0.0, 10.0)));
        assert_eq!(
            path.commands.len(),
            4,
            "three quarters, three cubics after the move"
        );
    }
}
