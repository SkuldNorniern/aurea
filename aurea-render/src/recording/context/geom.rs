//! Geometry the recorder snaps, bounds and clips with, in physical pixels unless noted.

use crate::geometry::Transform;
use crate::scene::command::{DrawCommand, quad_bounds};
use crate::scene::hit_test::path_extent;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::LineCap;
use aurea_raster::paint::LineJoin;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use core::f32::consts::SQRT_2;
use mantissa::{ceil, floor, round, sqrt};

/// The rectangle a path traces, when it is one axis-aligned rectangle.
pub(super) fn axis_aligned_rect(path: &Path) -> Option<Rect> {
    let mut points = [Point::default(); 5];
    let mut n = 0;
    for command in &path.commands {
        match command {
            PathCommand::MoveTo(p) | PathCommand::LineTo(p) => {
                *points.get_mut(n)? = *p;
                n += 1;
            }
            PathCommand::Close => {}
            PathCommand::QuadTo(..) | PathCommand::CubicTo(..) => return None,
        }
    }
    if n == 5 && near(points[0], points[4]) {
        n = 4;
    }
    if n != 4 {
        return None;
    }

    let horizontal_first = near_value(points[0].y, points[1].y)
        && near_value(points[1].x, points[2].x)
        && near_value(points[2].y, points[3].y)
        && near_value(points[3].x, points[0].x);
    let vertical_first = near_value(points[0].x, points[1].x)
        && near_value(points[1].y, points[2].y)
        && near_value(points[2].x, points[3].x)
        && near_value(points[3].y, points[0].y);
    if !horizontal_first && !vertical_first {
        return None;
    }

    let xs = [points[0].x, points[1].x, points[2].x, points[3].x];
    let ys = [points[0].y, points[1].y, points[2].y, points[3].y];
    let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
    let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    Some(near_box(Point::new(min_x, min_y), Point::new(max_x, max_y)))
}

fn near(a: Point, b: Point) -> bool {
    near_value(a.x, b.x) && near_value(a.y, b.y)
}

fn near_value(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

/// Whether `rect` covers only whole pixels.
pub(super) fn on_pixel_grid(rect: Rect) -> bool {
    [rect.x, rect.y, rect.right(), rect.bottom()]
        .iter()
        .all(|v| near_value(*v, round(*v)))
}

/// The corners of `r`, clockwise from its top left.
pub(super) fn corners(r: Rect) -> [Point; 4] {
    [
        Point::new(r.x, r.y),
        Point::new(r.x + r.width, r.y),
        Point::new(r.x + r.width, r.y + r.height),
        Point::new(r.x, r.y + r.height),
    ]
}

/// A closed four-sided path through `corners`.
pub(super) fn quad_path(corners: [Point; 4]) -> Path {
    let mut path = Path::new();
    path.commands.push(PathCommand::MoveTo(corners[0]));
    for corner in &corners[1..] {
        path.commands.push(PathCommand::LineTo(*corner));
    }
    path.commands.push(PathCommand::Close);
    path
}

pub(super) fn intersect_rects(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// How far a stroke with `paint` reaches past its path.
pub(super) fn stroke_reach(paint: &Paint) -> f32 {
    let half = paint.stroke_width / 2.0;
    let miter = if paint.line_join == LineJoin::Miter {
        half * paint.miter_limit.max(1.0)
    } else {
        half
    };
    let cap = if paint.line_cap == LineCap::Square {
        half * SQRT_2
    } else {
        half
    };
    miter.max(cap)
}

/// `rect` grown by `reach` on every side.
fn outset(rect: Rect, reach: f32) -> Rect {
    Rect::new(
        rect.x - reach,
        rect.y - reach,
        rect.width + 2.0 * reach,
        rect.height + 2.0 * reach,
    )
}

/// `rect` grown by half the stroke width when `paint` strokes.
fn stroke_bounds(rect: Rect, paint: &Paint) -> Rect {
    if paint.style == PaintStyle::Stroke && paint.stroke_width > 0.0 {
        outset(rect, paint.stroke_width / 2.0)
    } else {
        rect
    }
}

/// A rectangle's fill or stroke, snapped to whole pixels. Returns the rect and the stroke width.
pub(super) fn snap_rect(rect: Rect, paint: &Paint) -> (Rect, f32) {
    let stroke = paint.style == PaintStyle::Stroke && paint.stroke_width > 0.0;
    let width = if stroke {
        round(paint.stroke_width).max(1.0)
    } else {
        paint.stroke_width
    };
    let inset = if stroke { width / 2.0 } else { 0.0 };
    let (x, w) = snap_span(rect.x, rect.width, inset);
    let (y, h) = snap_span(rect.y, rect.height, inset);
    (Rect::new(x, y, w, h), width)
}

/// One axis of a snapped fill or stroke: its edges round on their own, `inset` in from each.
fn snap_span(start: f32, len: f32, inset: f32) -> (f32, f32) {
    if len <= 0.0 {
        return (round(start), 0.0);
    }
    let outer = round(start - inset);
    let end = round(start + len + inset);
    let size = (end - outer).max(1.0 + 2.0 * inset);
    (outer + inset, size - 2.0 * inset)
}

/// The whole pixels `rect` touches.
pub(super) fn whole_pixels(rect: Rect) -> Rect {
    let (x, y) = (floor(rect.x), floor(rect.y));
    Rect::new(x, y, ceil(rect.right()) - x, ceil(rect.bottom()) - y)
}

/// A clip's edges rounded to whole pixels, so it never cuts a half-covered row.
pub(super) fn snap_clip(rect: Rect) -> Rect {
    let (x, y) = (round(rect.x), round(rect.y));
    let (right, bottom) = (round(rect.x + rect.width), round(rect.y + rect.height));
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

/// The filled rect a level or upright `paint` stroke from `(x1, y1)` to `(x2, y2)` comes to, if
/// the fast rect path draws it as asked.
pub(super) fn rule_rect(x1: f32, y1: f32, x2: f32, y2: f32, paint: &Paint) -> Option<Rect> {
    if paint.stroke_width <= 0.0 || paint.needs_path_stroke() {
        return None;
    }
    let half = paint.stroke_width / 2.0;
    let horizontal = (y1 - y2).abs() < 1e-4;
    let vertical = (x1 - x2).abs() < 1e-4;
    if horizontal && !vertical {
        Some(Rect::new(
            x1.min(x2),
            y1 - half,
            (x2 - x1).abs(),
            paint.stroke_width,
        ))
    } else if vertical && !horizontal {
        Some(Rect::new(
            x1 - half,
            y1.min(y2),
            paint.stroke_width,
            (y2 - y1).abs(),
        ))
    } else {
        None
    }
}

/// A straight rule snapped: its ends round on their own like a fill's edges, its thickness rounds
/// as a whole so every rule of one width comes out alike.
pub(super) fn snap_rule(rect: Rect, horizontal: bool) -> Rect {
    let ((x, w), (y, h)) = if horizontal {
        (edges(rect.x, rect.width), keep(rect.y, rect.height))
    } else {
        (keep(rect.x, rect.width), edges(rect.y, rect.height))
    };
    Rect::new(x, y, w, h)
}

/// Thickness rounded to whole pixels, centred on the original.
fn keep(start: f32, len: f32) -> (f32, f32) {
    let size = round(len).max(1.0);
    (round(start + (len - size) / 2.0), size)
}

/// Both ends rounded to whole pixels.
fn edges(start: f32, len: f32) -> (f32, f32) {
    let outer = round(start);
    (outer, (round(start + len) - outer).max(1.0))
}

/// What a transform's linear part does to shapes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum LinearMap {
    /// Collapses the plane to a line or a point, or is not finite. Nothing is drawn.
    Singular,
    /// Turns, mirrors and scales alike in both directions, by this much: circles stay circles.
    Similar(f32),
    /// Stretches or shears: circles become ellipses.
    General,
}

/// Sorts `t` by what its linear part does to shapes.
pub(super) fn classify(t: Transform) -> LinearMap {
    let (a2, b2) = (t.m11 * t.m11 + t.m12 * t.m12, t.m21 * t.m21 + t.m22 * t.m22);
    let dot = t.m11 * t.m21 + t.m12 * t.m22;
    let det = t.m11 * t.m22 - t.m12 * t.m21;
    if !(a2.is_finite() && b2.is_finite() && det.is_finite()) || det * det <= 1e-12 * a2 * b2 {
        return LinearMap::Singular;
    }
    if (a2 - b2).abs() <= 1e-4 * a2.max(b2) && dot.abs() <= 1e-4 * a2.max(b2) {
        LinearMap::Similar(sqrt(det.abs()))
    } else {
        LinearMap::General
    }
}

/// Signed distance from `p` to the rounded rectangle `rect`: negative inside.
pub(super) fn rounded_distance(rect: Rect, radius: f32, p: Point) -> f32 {
    let (hx, hy) = (rect.width / 2.0, rect.height / 2.0);
    let r = radius.max(0.0).min(hx).min(hy);
    let qx = (p.x - rect.x - hx).abs() - (hx - r);
    let qy = (p.y - rect.y - hy).abs() - (hy - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    sqrt(ox * ox + oy * oy) + qx.max(qy).min(0.0) - r
}

/// The box from `low` to `high` with its edges brought within reach of a frame. An edge far out
/// would take the digits of the one across from it, as a box keeps a corner and a size.
pub(super) fn near_box(low: Point, high: Point) -> Rect {
    const FAR: f32 = 131_072.0;
    let near = |v: f32| v.clamp(-FAR, FAR);
    let (x, y) = (near(low.x), near(low.y));
    Rect::new(x, y, near(high.x) - x, near(high.y) - y)
}

/// The box around `path`, empty for no points.
pub(super) fn path_box(path: &Path) -> Rect {
    path_extent(path).map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |(low, high)| {
        near_box(low, high)
    })
}

/// The box a recorded command can paint, for damage and hit tests.
pub(super) fn command_bounds(command: &DrawCommand) -> Rect {
    if matches!(command, DrawCommand::Clear(_)) {
        return Rect::new(0.0, 0.0, f32::MAX, f32::MAX);
    }
    let bounds = painted_box(command);
    near_box(
        Point::new(bounds.x, bounds.y),
        Point::new(bounds.right(), bounds.bottom()),
    )
}

fn painted_box(command: &DrawCommand) -> Rect {
    match command {
        DrawCommand::Clear(_) => Rect::new(0.0, 0.0, f32::MAX, f32::MAX),
        DrawCommand::DrawRect(rect, paint) => stroke_bounds(*rect, paint),
        DrawCommand::DrawRoundRect(rect, _, paint) => stroke_bounds(*rect, paint),
        DrawCommand::DrawCircle(center, radius, paint) => stroke_bounds(
            near_box(
                Point::new(center.x - radius, center.y - radius),
                Point::new(center.x + radius, center.y + radius),
            ),
            paint,
        ),
        DrawCommand::Backdrop(rect, _) => *rect,
        DrawCommand::DrawShadow(rect, _, blur, _) => outset(*rect, blur * 3.0),
        DrawCommand::DrawColumns(x, wide, spans, _) => {
            let (mut top, mut bottom) = (f32::MAX, f32::MIN);
            for &(t, b) in spans {
                top = top.min(t);
                bottom = bottom.max(b);
            }
            Rect::new(*x, top, *wide * spans.len() as f32, (bottom - top).max(0.0))
        }
        DrawCommand::DrawImageRect(_, dest, _)
        | DrawCommand::DrawImageRegion(_, _, dest, _)
        | DrawCommand::DrawYuv(_, dest, _)
        | DrawCommand::DrawTexture(_, _, dest, _) => *dest,
        DrawCommand::DrawImageQuad(_, _, quad, _) | DrawCommand::DrawTextureQuad(_, _, quad, _) => {
            quad_bounds(quad)
        }
        DrawCommand::DrawGlyphMask(mask, origin, _) => {
            Rect::new(origin.x, origin.y, mask.width as f32, mask.height as f32)
        }
        DrawCommand::ShadeRect(rect, _) => *rect,
        DrawCommand::ShadePath(path, _) => path_box(path),
        DrawCommand::DrawPath(path, paint) => {
            let bounds = path_box(path);
            if paint.style == PaintStyle::Stroke && paint.stroke_width > 0.0 {
                outset(bounds, stroke_reach(paint))
            } else {
                bounds
            }
        }
    }
}
