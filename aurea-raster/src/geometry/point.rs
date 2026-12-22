use crate::math::hypot;

/// A position. `Point` is in the caller's space, usually logical pixels (`f32`); `Point<i32>`
/// is whole pixels that may lie left of or above the origin, such as a window's place on the
/// desktop.
///
/// ```
/// use aurea_raster::geometry::point::Point;
///
/// let on_left_monitor: Point<i32> = (-1920, 40).into();
/// assert_eq!(on_left_monitor, Point::new(-1920, 40));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Point<T = f32> {
    /// Horizontal position.
    pub x: T,
    /// Vertical position.
    pub y: T,
}

impl<T> Point<T> {
    /// A point at `x`, `y`.
    pub const fn new(x: T, y: T) -> Self {
        Self { x, y }
    }
}

impl Point {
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

impl<T> From<(T, T)> for Point<T> {
    fn from((x, y): (T, T)) -> Self {
        Self { x, y }
    }
}

impl<T: PartialEq> PartialEq<(T, T)> for Point<T> {
    fn eq(&self, other: &(T, T)) -> bool {
        self.x == other.0 && self.y == other.1
    }
}

impl<T> From<Point<T>> for (T, T) {
    fn from(point: Point<T>) -> Self {
        (point.x, point.y)
    }
}
