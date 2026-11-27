use super::color::Color;
use crate::geometry::point::Point;
use crate::math::sqrt;
use alloc::vec::Vec;

/// Linear gradient.
#[derive(Debug, Clone)]
pub struct LinearGradient {
    /// Start point.
    pub start: Point,
    /// End point.
    pub end: Point,
    /// Colour stops, by offset.
    pub stops: Vec<GradientStop>,
}

impl LinearGradient {
    /// The axis moved half a pixel in at each end, so the pixels at the ends take the end colours.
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

/// Radial gradient.
#[derive(Debug, Clone)]
pub struct RadialGradient {
    /// Centre point.
    pub center: Point,
    /// Radius.
    pub radius: f32,
    /// Colour stops, by offset.
    pub stops: Vec<GradientStop>,
}

/// Gradient stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// How far into the pattern the stroke starts.
    pub offset: f32,
    /// Text color.
    pub color: Color,
}
