use crate::math::hypot;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[allow(clippy::cast_possible_truncation)]
    pub const fn from_f64(x: f64, y: f64) -> Self {
        Self::new(x as f32, y as f32)
    }

    pub fn distance_to(self, other: Self) -> f32 {
        hypot(other.x - self.x, other.y - self.y)
    }
}
