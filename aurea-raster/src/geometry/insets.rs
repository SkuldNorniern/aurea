/// Distances in from the four edges of a rectangle, in logical pixels: a safe area, padding.
///
/// ```
/// use aurea_raster::geometry::insets::Insets;
///
/// let notch = Insets::new(0.0, 47.0, 0.0, 34.0);
/// assert_eq!(notch.vertical(), 81.0);
/// assert_eq!(Insets::uniform(4.0).horizontal(), 8.0);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Insets {
    /// In from the left edge.
    pub left: f32,
    /// In from the top edge.
    pub top: f32,
    /// In from the right edge.
    pub right: f32,
    /// In from the bottom edge.
    pub bottom: f32,
}

impl Insets {
    /// Insets of `left`, `top`, `right` and `bottom`.
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The same inset on every edge.
    pub const fn uniform(by: f32) -> Self {
        Self::new(by, by, by, by)
    }

    /// Left and right together.
    pub fn horizontal(self) -> f32 {
        self.left + self.right
    }

    /// Top and bottom together.
    pub fn vertical(self) -> f32 {
        self.top + self.bottom
    }
}

impl From<[f32; 4]> for Insets {
    /// From `[left, top, right, bottom]`.
    fn from([left, top, right, bottom]: [f32; 4]) -> Self {
        Self::new(left, top, right, bottom)
    }
}

impl From<Insets> for [f32; 4] {
    /// To `[left, top, right, bottom]`.
    fn from(insets: Insets) -> Self {
        [insets.left, insets.top, insets.right, insets.bottom]
    }
}

impl PartialEq<[f32; 4]> for Insets {
    fn eq(&self, other: &[f32; 4]) -> bool {
        *self == Self::from(*other)
    }
}
