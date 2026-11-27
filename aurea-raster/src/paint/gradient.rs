use super::color::Color;
use crate::geometry::point::Point;
use crate::math::sqrt;
use alloc::vec::Vec;

#[derive(Debug, Clone)]
pub struct LinearGradient {
    pub start: Point,
    pub end: Point,
    pub stops: Vec<GradientStop>,
}

impl LinearGradient {
    pub fn pixel_axis(&self) -> (Point, Point) {
        let (dx, dy) = (self.end.x - self.start.x, self.end.y - self.start.y);
        let len = sqrt(dx * dx + dy * dy);
        if len.is_nan() || len <= 1.0 {
            return (self.start, self.end);
        }
        let (ix, iy) = (dx / len * 0.5, dy / len * 0.5);
        (
            Point::new(self.start.x + ix, self.start.y + iy),
            Point::new(self.end.x - ix, self.end.y - iy),
        )
    }
}

#[derive(Debug, Clone)]
pub struct RadialGradient {
    pub center: Point,
    pub radius: f32,
    pub stops: Vec<GradientStop>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    pub offset: f32,
    pub color: Color,
}
