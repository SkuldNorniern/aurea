//! Hit testing for shapes and paths.

use alloc::vec::Vec;

use aurea_raster::geometry::path::FillRule;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::raster::path::tessellate_path_into;

/// Whether a fill of `path` covers `point`, by the path's fill rule.
pub fn hit_test_path(path: &Path, point: Point) -> bool {
    if !hit_test_rect(path_bounds(path), point) {
        return false;
    }
    let mut edges = Vec::new();
    tessellate_path_into(path, &mut edges);
    // how often the outline winds around the point: the edges a line to the right crosses
    let winding: i32 = edges
        .iter()
        .filter(|edge| edge.y_min <= point.y && point.y < edge.y_max)
        .filter(|edge| edge.x_at_y(point.y) > point.x)
        .map(|edge| edge.dir)
        .sum();
    match path.fill_rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

/// Returns true if the point is inside the rectangle (inclusive edges).
pub fn hit_test_rect(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}

/// Returns true if the point is inside `rect` with corners of `radius`.
pub fn hit_test_round_rect(rect: Rect, radius: f32, point: Point) -> bool {
    if !hit_test_rect(rect, point) {
        return false;
    }
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0).max(0.0);
    // Not `clamp`: it panics when the bounds cross, which rounding can cause at r == width / 2.
    let cx = point.x.max(rect.x + r).min(rect.x + rect.width - r);
    let cy = point.y.max(rect.y + r).min(rect.y + rect.height - r);
    let (dx, dy) = (point.x - cx, point.y - cy);
    dx * dx + dy * dy <= r * r
}
/// Returns true if the point is inside the circle (distance <= radius).
pub fn hit_test_circle(center: Point, radius: f32, point: Point) -> bool {
    let dx = point.x - center.x;
    let dy = point.y - center.y;
    let dist_squared = dx * dx + dy * dy;
    dist_squared <= radius * radius
}

pub(crate) fn path_bounds(path: &Path) -> Rect {
    if path.commands.is_empty() {
        return Rect::new(0.0, 0.0, 0.0, 0.0);
    }

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    let mut current_point = Point::new(0.0, 0.0);
    let mut has_point = false;

    for command in &path.commands {
        match command {
            PathCommand::MoveTo(p) | PathCommand::LineTo(p) => {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
                current_point = *p;
                has_point = true;
            }
            PathCommand::QuadTo(p1, p2) => {
                for p in [current_point, *p1, *p2] {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                current_point = *p2;
            }
            PathCommand::CubicTo(p1, p2, p3) => {
                for p in [current_point, *p1, *p2, *p3] {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                current_point = *p3;
            }
            PathCommand::Close => {}
        }
    }

    if !has_point {
        return Rect::new(0.0, 0.0, 0.0, 0.0);
    }

    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_full_round_rect_hit_survives_rounding() {
        for i in 0..20_000u16 {
            let x = 1000.0 + f32::from(i) * 0.137;
            let rect = Rect::new(x, x, 33.3, 33.3);
            assert!(hit_test_round_rect(rect, 99.0, rect.center()));
        }
    }

    #[test]
    fn a_path_is_hit_where_it_is_filled() {
        let square = |x: f32| {
            let at = |dx: f32, y: f32| Point::new(x + dx, y);
            [
                PathCommand::MoveTo(at(0.0, 0.0)),
                PathCommand::LineTo(at(10.0, 0.0)),
                PathCommand::LineTo(at(10.0, 10.0)),
                PathCommand::LineTo(at(0.0, 10.0)),
            ]
        };
        let mut path = Path::new();
        // both left open, and one over the other
        path.commands.extend(square(0.0));
        path.commands.extend(square(5.0));
        let hit = |path: &Path, x: f32| hit_test_path(path, Point::new(x, 5.0));
        assert!([1.0, 7.0, 14.0].iter().all(|&x| hit(&path, x)));
        assert!(!hit(&path, 15.5));
        path.fill_rule = FillRule::EvenOdd;
        assert!(hit(&path, 1.0) && !hit(&path, 7.0));
    }

    #[test]
    fn path_bounds_hold_every_point_of_a_curve() {
        let (p0, p1, p2, p3) = (
            Point::new(0.0, 0.0),
            Point::new(7.0, 93.0),
            Point::new(61.0, -71.0),
            Point::new(100.0, 13.0),
        );
        let path = Path {
            commands: vec![PathCommand::MoveTo(p0), PathCommand::CubicTo(p1, p2, p3)],
            ..Path::new()
        };
        let b = path_bounds(&path);
        for i in 0..=1000u16 {
            let p = cubic_bezier(p0, p1, p2, p3, f32::from(i) / 1000.0);
            assert!(
                p.x >= b.x && p.x <= b.x + b.width && p.y >= b.y && p.y <= b.y + b.height,
                "{p:?} outside {b:?}"
            );
        }
    }
}
