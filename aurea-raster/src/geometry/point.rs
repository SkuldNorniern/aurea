use crate::math::hypot;

/// A position in the caller's space, usually pixels.
///
/// ```
/// use aurea_raster::geometry::point::Point;
///
/// let a = Point::new(0.0, 0.0);
/// assert_eq!(a.distance_to(Point::new(3.0, 4.0)), 5.0);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    /// Horizontal position.
    pub x: f32,
    /// Vertical position.
    pub y: f32,
}

impl Point {
    /// A point at `x`, `y`.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// From `f64` coordinates, rounded to `f32`.
    #[allow(clippy::cast_possible_truncation)]
    pub const fn from_f64(x: f64, y: f64) -> Self {
        Self::new(x as f32, y as f32)
    }

    /// Straight line distance to `other`.
    pub fn distance_to(self, other: Self) -> f32 {
        hypot(other.x - self.x, other.y - self.y)
    }
}
