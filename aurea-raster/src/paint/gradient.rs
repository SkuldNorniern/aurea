use super::color::Color;
use crate::geometry::point::Point;
use crate::math::sqrt;
use alloc::vec::Vec;

/// A colour ramp along a line from `start` to `end`. Stops must be sorted by `offset`.
#[derive(Debug, Clone)]
pub struct LinearGradient {
    /// Where offset 0 is.
    pub start: Point,
    /// Where offset 1 is.
    pub end: Point,
    /// Colour stops, by offset.
    pub stops: Vec<GradientStop>,
}

impl LinearGradient {
    /// `start` and `end` moved half a pixel in along the line, so the end pixels take the end
    /// colours. Lines of 1 pixel or less are returned as they are.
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

/// A colour ramp from `center` out to `radius`. Stops must be sorted by `offset`.
#[derive(Debug, Clone)]
pub struct RadialGradient {
    /// Where offset 0 is.
    pub center: Point,
    /// Where offset 1 is, in pixels from `center`.
    pub radius: f32,
    /// Colour stops, by offset.
    pub stops: Vec<GradientStop>,
}

/// One colour at a position along a gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// Position along the gradient, `0.0` to `1.0`.
    pub offset: f32,
    /// The colour at `offset`.
    pub color: Color,
}
