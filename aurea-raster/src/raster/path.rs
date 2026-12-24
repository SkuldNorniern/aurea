//! Path tessellation for the CPU rasterizer.

use crate::geometry::path::Path;
use crate::geometry::path::PathCommand;
use crate::geometry::point::Point;
use crate::math::{ceil, hypot, sqrt};
use crate::numeric::f32_to_u32_clamped;
use alloc::vec::Vec;

/// The furthest out a point is kept, further than any picture reaches. Past it an `f32` has too few
/// digits left to say where a line crosses a picture.
pub(super) const FAR: f32 = 131_072.0;

/// The part of the line from `a` to `b` where neither coordinate is past [`FAR`].
pub(super) fn near_part(a: Point, b: Point) -> Option<(Point, Point)> {
    let (x, y) = (span(a.x, b.x)?, span(a.y, b.y)?);
    let (from, to) = (x.0.max(y.0), x.1.min(y.1));
    let at = |t: f64| Point::new(between(a.x, b.x, t), between(a.y, b.y, t));
    let from_a = if from > 0.0 { at(from) } else { a };
    (from < to).then(|| (from_a, if to < 1.0 { at(to) } else { b }))
}

/// Where on the way from `a` to `b`, 0 to 1, a coordinate is not past [`FAR`].
fn span(a: f32, b: f32) -> Option<(f64, f64)> {
    if a == b {
        return (a.abs() <= FAR).then_some((0.0, 1.0));
    }
    let along = |edge: f32| (f64::from(edge) - f64::from(a)) / (f64::from(b) - f64::from(a));
    let (first, last) = if a < b { (-FAR, FAR) } else { (FAR, -FAR) };
    let (from, to) = (along(first).max(0.0), along(last).min(1.0));
    (from < to).then_some((from, to))
}

#[allow(clippy::cast_possible_truncation)] // at most FAR, or one of the ends
fn between(a: f32, b: f32, t: f64) -> f32 {
    (f64::from(a) + (f64::from(b) - f64::from(a)) * t) as f32
}

/// Adds the line from `a` to `b`. What is past [`FAR`] to a side is moved to that side, where it
/// still counts for the fill, and what is past it above or below is left out.
#[inline]
fn push_line(edges: &mut Vec<Edge>, a: Point, b: Point) {
    if [a.x, a.y, b.x, b.y].iter().all(|v| v.abs() <= FAR) {
        if let Some(edge) = Edge::between(a, b) {
            edges.push(edge);
        }
        return;
    }
    let Some((from, to)) = span(a.y, b.y) else {
        return;
    };
    let (enter, leave) = span(a.x, b.x).unwrap_or((to, to));
    let at = |t: f64| Point::new(between(a.x, b.x, t).clamp(-FAR, FAR), between(a.y, b.y, t));
    let cuts = [from, enter.clamp(from, to), leave.clamp(from, to), to];
    for pair in cuts.windows(2) {
        edges.extend(Edge::new(at(pair[0]), at(pair[1])));
    }
}

/// One edge for path filling: y range, x at the top, and dx/dy slope.
#[derive(Debug, Clone, Copy)]
pub struct Edge {
    /// Top of the edge.
    pub y_min: f32,
    /// Bottom of the edge.
    pub y_max: f32,
    /// X at the top.
    pub x_at_y_min: f32,
    /// Change in x per unit y.
    pub slope: f32,
    /// 1 where the outline runs down, -1 where it runs up.
    pub dir: i32,
}

impl Edge {
    /// An edge between two points, or None when horizontal or not finite.
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::raster::path::Edge;
    ///
    /// let up = Edge::new(Point::new(0.0, 10.0), Point::new(0.0, 0.0)).unwrap();
    /// assert_eq!((up.y_min, up.y_max, up.dir), (0.0, 10.0, -1));
    /// assert!(Edge::new(Point::new(0.0, 5.0), Point::new(9.0, 5.0)).is_none());
    /// ```
    pub fn new(p1: Point, p2: Point) -> Option<Self> {
        if ![p1.x, p1.y, p2.x, p2.y].iter().all(|v| v.is_finite()) {
            return None;
        }
        Self::between(p1, p2)
    }

    /// [`Self::new`] for points known to be finite.
    #[inline]
    fn between(p1: Point, p2: Point) -> Option<Self> {
        let dir = if p1.y <= p2.y { 1 } else { -1 };
        let (p1, p2) = if p1.y <= p2.y { (p1, p2) } else { (p2, p1) };

        // each one dropped leaves its outline open by its height
        if p2.y - p1.y < 1e-6 {
            return None;
        }

        let slope = (p2.x - p1.x) / (p2.y - p1.y);

        Some(Self {
            y_min: p1.y,
            y_max: p2.y,
            x_at_y_min: p1.x,
            slope,
            dir,
        })
    }

    /// X where the edge crosses row `y`.
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::raster::path::Edge;
    ///
    /// let edge = Edge::new(Point::new(0.0, 0.0), Point::new(10.0, 10.0)).unwrap();
    /// assert_eq!(edge.x_at_y(4.0), 4.0);
    /// ```
    pub fn x_at_y(&self, y: f32) -> f32 {
        if y < self.y_min {
            self.x_at_y_min
        } else if y > self.y_max {
            self.x_at_y_min + self.slope * (self.y_max - self.y_min)
        } else {
            self.x_at_y_min + self.slope * (y - self.y_min)
        }
    }
}

/// Converts a path into a list of edges for the path filler (lines, quads and cubics
/// subdivided), reusing `edges`' allocation instead of allocating a fresh `Vec`. Contours left
/// open are closed with a line, as filling has no use for an open one, and commands with a point
/// that is not a number are skipped.
///
/// ```
/// use aurea_raster::geometry::path::{Path, PathCommand};
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::raster::path::{Edge, tessellate_path_into};
///
/// let mut path = Path::new();
/// path.commands.push(PathCommand::MoveTo(Point::new(0.0, 0.0)));
/// path.commands.push(PathCommand::LineTo(Point::new(10.0, 0.0)));
/// path.commands.push(PathCommand::LineTo(Point::new(0.0, 10.0)));
/// path.commands.push(PathCommand::Close);
/// let mut edges: Vec<Edge> = Vec::new();
/// tessellate_path_into(&path, &mut edges);
/// // the flat top edge is dropped
/// assert_eq!(edges.len(), 2);
/// ```
pub fn tessellate_path_into(path: &Path, edges: &mut Vec<Edge>) {
    edges.clear();
    let mut start = None;
    let mut at = Point::new(0.0, 0.0);

    for command in path.commands.iter().filter_map(|c| c.drawn()) {
        match command {
            PathCommand::MoveTo(p) => {
                close(edges, at, start);
                start = Some(p);
                at = p;
            }
            PathCommand::LineTo(p) => {
                let from = if start.is_some() { at } else { p };
                start.get_or_insert(p);
                push_line(edges, from, p);
                at = p;
            }
            PathCommand::QuadTo(c, p) => {
                let from = if start.is_some() { at } else { c };
                start.get_or_insert(c);
                tessellate_quad(from, c, p, edges);
                at = p;
            }
            PathCommand::CubicTo(c1, c2, p) => {
                let from = if start.is_some() { at } else { c1 };
                start.get_or_insert(c1);
                tessellate_cubic(from, c1, c2, p, edges);
                at = p;
            }
            PathCommand::Close => {
                close(edges, at, start);
                at = start.unwrap_or(at);
            }
        }
    }
    close(edges, at, start);
}

fn close(edges: &mut Vec<Edge>, at: Point, start: Option<Point>) {
    if let Some(start) = start {
        push_line(edges, at, start);
    }
}

const FLATNESS: f32 = 0.04;

fn curve_steps(degree: f32, dd: f32) -> u16 {
    let n = ceil(sqrt(degree * (degree - 1.0) / 8.0 * dd / FLATNESS));
    u16::try_from(f32_to_u32_clamped(n).clamp(1, 256)).unwrap_or(256)
}

fn second_difference(a: Point, b: Point, c: Point) -> f32 {
    hypot(a.x - 2.0 * b.x + c.x, a.y - 2.0 * b.y + c.y)
}

/// How many straight pieces the quadratic `p0, p1, p2` is cut into when flattened.
///
/// ```
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::raster::path::quad_steps;
///
/// // a straight quad needs one piece
/// let steps = quad_steps(Point::new(0.0, 0.0), Point::new(5.0, 0.0), Point::new(10.0, 0.0));
/// assert_eq!(steps, 1);
/// ```
pub fn quad_steps(p0: Point, p1: Point, p2: Point) -> u16 {
    curve_steps(2.0, second_difference(p0, p1, p2))
}

/// How many straight pieces the cubic `p0, p1, p2, p3` is cut into when flattened.
///
/// ```
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::raster::path::cubic_steps;
///
/// let steps = cubic_steps(
///     Point::new(0.0, 0.0),
///     Point::new(3.0, 0.0),
///     Point::new(6.0, 0.0),
///     Point::new(9.0, 0.0),
/// );
/// assert_eq!(steps, 1);
/// ```
pub fn cubic_steps(p0: Point, p1: Point, p2: Point, p3: Point) -> u16 {
    let dd = second_difference(p0, p1, p2).max(second_difference(p1, p2, p3));
    curve_steps(3.0, dd)
}

fn tessellate_quad(p0: Point, p1: Point, p2: Point, edges: &mut Vec<Edge>) {
    let steps = quad_steps(p0, p1, p2);
    let mut prev = p0;
    for i in 1..=steps {
        let t = f32::from(i) / f32::from(steps);
        let p = quadratic_bezier(p0, p1, p2, t);
        push_line(edges, prev, p);
        prev = p;
    }
}

fn tessellate_cubic(p0: Point, p1: Point, p2: Point, p3: Point, edges: &mut Vec<Edge>) {
    let steps = cubic_steps(p0, p1, p2, p3);
    let mut prev = p0;
    for i in 1..=steps {
        let t = f32::from(i) / f32::from(steps);
        let p = cubic_bezier(p0, p1, p2, p3, t);
        push_line(edges, prev, p);
        prev = p;
    }
}

fn quadratic_bezier(p0: Point, p1: Point, p2: Point, t: f32) -> Point {
    let mt = 1.0 - t;
    let mt2 = mt * mt;
    let t2 = t * t;

    Point::new(
        mt2 * p0.x + 2.0 * mt * t * p1.x + t2 * p2.x,
        mt2 * p0.y + 2.0 * mt * t * p1.y + t2 * p2.y,
    )
}

fn cubic_bezier(p0: Point, p1: Point, p2: Point, p3: Point, t: f32) -> Point {
    let mt = 1.0 - t;
    let mt2 = mt * mt;
    let mt3 = mt2 * mt;
    let t2 = t * t;
    let t3 = t2 * t;

    Point::new(
        mt3 * p0.x + 3.0 * mt2 * t * p1.x + 3.0 * mt * t2 * p2.x + t3 * p3.x,
        mt3 * p0.y + 3.0 * mt2 * t * p1.y + 3.0 * mt * t2 * p2.y + t3 * p3.y,
    )
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn edges_need_finite_points() {
        let at = |x, y| Point::new(x, y);
        assert!(Edge::new(at(0.0, 0.0), at(1.0, 1.0)).is_some());
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(Edge::new(at(bad, 0.0), at(1.0, 1.0)).is_none());
            assert!(Edge::new(at(0.0, 0.0), at(1.0, bad)).is_none());
        }
    }

    #[test]
    fn curves_flatten_within_the_tolerance() {
        let wide = [
            Point::new(0.0, 0.0),
            Point::new(400.0, 260.0),
            Point::new(800.0, -200.0),
            Point::new(1280.0, 0.0),
        ];
        let tight = [
            Point::new(10.0, 10.0),
            Point::new(14.0, 2.0),
            Point::new(18.0, 18.0),
            Point::new(12.0, 11.0),
        ];
        for [p0, p1, p2, p3] in [wide, tight] {
            let n = cubic_steps(p0, p1, p2, p3);
            let at = |t: f32| cubic_bezier(p0, p1, p2, p3, t);
            for i in 0..n {
                let (a, b) = (f32::from(i), f32::from(n));
                let (s, e, m) = (at(a / b), at((a + 1.0) / b), at((a + 0.5) / b));
                let chord = Point::new((s.x + e.x) / 2.0, (s.y + e.y) / 2.0);
                assert!(
                    hypot(chord.x - m.x, chord.y - m.y) <= FLATNESS + 1e-3,
                    "{n} chords"
                );
            }
        }
        assert!(cubic_steps(wide[0], wide[1], wide[2], wide[3]) > 8);
        assert!(
            quad_steps(
                Point::new(0.0, 0.0),
                Point::new(1.0, 1.0),
                Point::new(2.0, 0.0)
            ) <= 5
        );
        assert_eq!(
            quad_steps(
                Point::new(0.0, 0.0),
                Point::new(1.0, 0.0),
                Point::new(2.0, 0.0)
            ),
            1
        );
    }
}
