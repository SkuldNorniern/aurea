use super::point::Point;

/// A rectangle, given by its top-left corner and its size.
///
/// Edges are at `x`, `y`, [`Rect::right`] and [`Rect::bottom`]. Its area is `x..right` by
/// `y..bottom`, so it is empty when the width or height is 0 or less.
///
/// ```
/// use aurea_raster::geometry::rect::Rect;
///
/// let page = Rect::new(0.0, 0.0, 200.0, 100.0);
/// let (sidebar, body) = page.split_left(50.0, 10.0);
/// assert_eq!(sidebar.width, 50.0);
/// assert_eq!(body.x, 60.0);
/// assert_eq!(body.width, 140.0);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    /// Horizontal position.
    pub x: f32,
    /// Vertical position.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl Rect {
    /// A rectangle from its top-left corner and size.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// From `f64` values, rounded to `f32`.
    #[allow(clippy::cast_possible_truncation)]
    pub const fn from_f64(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self::new(x as f32, y as f32, width as f32, height as f32)
    }

    /// From `top_left` to `bottom_right`. A corner past the other gives a negative size, see
    /// [`Rect::is_empty`].
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let r = Rect::from_points(Point::new(1.0, 2.0), Point::new(5.0, 8.0));
    /// assert_eq!(r, Rect::new(1.0, 2.0, 4.0, 6.0));
    /// ```
    pub fn from_points(top_left: Point, bottom_right: Point) -> Self {
        Self {
            x: top_left.x,
            y: top_left.y,
            width: bottom_right.x - top_left.x,
            height: bottom_right.y - top_left.y,
        }
    }

    /// The x just past the right edge.
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    /// The y just past the bottom edge.
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    /// Whether it has no area: a width or height of 0 or less.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// assert!(Rect::new(0.0, 0.0, 0.0, 10.0).is_empty());
    /// assert!(!Rect::new(0.0, 0.0, 1.0, 1.0).is_empty());
    /// ```
    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    /// Whether `point` falls inside, edges included.
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let r = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// assert!(r.contains(Point::new(10.0, 10.0)));
    /// assert!(!r.contains(Point::new(10.5, 5.0)));
    /// ```
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x
            && point.x <= self.right()
            && point.y >= self.y
            && point.y <= self.bottom()
    }

    /// Whether the two rectangles share any area. Rectangles that only touch at an edge do not.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let a = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// assert!(a.intersects(Rect::new(5.0, 5.0, 10.0, 10.0)));
    /// assert!(!a.intersects(Rect::new(10.0, 0.0, 10.0, 10.0)));
    /// ```
    pub fn intersects(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    /// The area the two have in common, or `None` when they have none. Edges that only touch
    /// give `None`.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let a = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// let b = Rect::new(5.0, 5.0, 10.0, 10.0);
    /// assert_eq!(a.intersection(b), Some(Rect::new(5.0, 5.0, 5.0, 5.0)));
    /// ```
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= x || bottom <= y {
            return None;
        }
        Some(Self::new(x, y, right - x, bottom - y))
    }

    /// The smallest rectangle holding both. An empty one is skipped, so the other comes back as
    /// is.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let a = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// let b = Rect::new(20.0, 20.0, 5.0, 5.0);
    /// assert_eq!(a.union(b), Rect::new(0.0, 0.0, 25.0, 25.0));
    /// ```
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self::new(x, y, right - x, bottom - y)
    }

    /// The middle point.
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let r = Rect::new(0.0, 0.0, 10.0, 20.0);
    /// assert_eq!(r.center(), Point::new(5.0, 10.0));
    /// ```
    pub fn center(self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Shrunk by `by` on every side, never below zero size; a negative `by` grows it.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let r = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// assert_eq!(r.inset(2.0), Rect::new(2.0, 2.0, 6.0, 6.0));
    /// ```
    pub fn inset(self, by: f32) -> Self {
        self.inset_xy(by, by)
    }

    /// Shrunk by `x` on the left and right and `y` on the top and bottom.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let r = Rect::new(0.0, 0.0, 10.0, 20.0).inset_xy(1.0, 5.0);
    /// assert_eq!(r, Rect::new(1.0, 5.0, 8.0, 10.0));
    /// ```
    pub fn inset_xy(self, x: f32, y: f32) -> Self {
        Self::new(
            self.x + x,
            self.y + y,
            (self.width - 2.0 * x).max(0.0),
            (self.height - 2.0 * y).max(0.0),
        )
    }

    /// Cuts a `width` strip off the left. Returns it and the rest on the right, with `gap`
    /// between. `width` is kept to the rectangle's own width.
    pub fn split_left(self, width: f32, gap: f32) -> (Self, Self) {
        let width = width.clamp(0.0, self.width.max(0.0));
        let rest = (self.width - width - gap).max(0.0);
        (
            Self::new(self.x, self.y, width, self.height),
            Self::new(self.right() - rest, self.y, rest, self.height),
        )
    }

    /// Cuts a `width` strip off the right. Returns it and the rest on the left, with `gap`
    /// between. `width` is kept to the rectangle's own width.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let (strip, rest) = Rect::new(0.0, 0.0, 100.0, 40.0).split_right(30.0, 10.0);
    /// assert_eq!(strip, Rect::new(70.0, 0.0, 30.0, 40.0));
    /// assert_eq!(rest, Rect::new(0.0, 0.0, 60.0, 40.0));
    /// ```
    pub fn split_right(self, width: f32, gap: f32) -> (Self, Self) {
        let width = width.clamp(0.0, self.width.max(0.0));
        let rest = (self.width - width - gap).max(0.0);
        (
            Self::new(self.right() - width, self.y, width, self.height),
            Self::new(self.x, self.y, rest, self.height),
        )
    }

    /// Cuts a `height` strip off the top. Returns it and the rest below, with `gap` between.
    /// `height` is kept to the rectangle's own height.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let (bar, body) = Rect::new(0.0, 0.0, 100.0, 40.0).split_top(10.0, 5.0);
    /// assert_eq!(bar, Rect::new(0.0, 0.0, 100.0, 10.0));
    /// assert_eq!(body, Rect::new(0.0, 15.0, 100.0, 25.0));
    /// ```
    pub fn split_top(self, height: f32, gap: f32) -> (Self, Self) {
        let height = height.clamp(0.0, self.height.max(0.0));
        let rest = (self.height - height - gap).max(0.0);
        (
            Self::new(self.x, self.y, self.width, height),
            Self::new(self.x, self.bottom() - rest, self.width, rest),
        )
    }

    /// Cuts a `height` strip off the bottom. Returns it and the rest above, with `gap` between.
    /// `height` is kept to the rectangle's own height.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let (foot, body) = Rect::new(0.0, 0.0, 100.0, 40.0).split_bottom(10.0, 5.0);
    /// assert_eq!(foot, Rect::new(0.0, 30.0, 100.0, 10.0));
    /// assert_eq!(body, Rect::new(0.0, 0.0, 100.0, 25.0));
    /// ```
    pub fn split_bottom(self, height: f32, gap: f32) -> (Self, Self) {
        let height = height.clamp(0.0, self.height.max(0.0));
        let rest = (self.height - height - gap).max(0.0);
        (
            Self::new(self.x, self.bottom() - height, self.width, height),
            Self::new(self.x, self.y, self.width, rest),
        )
    }

    /// Column `index` of `count` equal columns with `gap` between them. An `index` past the
    /// last column gives the last one. `count` of 0 counts as 1.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let row = Rect::new(10.0, 0.0, 100.0, 20.0);
    /// assert_eq!(row.column(1, 3, 5.0), Rect::new(45.0, 0.0, 30.0, 20.0));
    /// ```
    pub fn column(self, index: usize, count: usize, gap: f32) -> Self {
        let count = count.max(1);
        #[allow(clippy::cast_precision_loss)]
        let (n, i) = (count as f32, index.min(count - 1) as f32);
        let width = ((self.width - gap * (n - 1.0)) / n).max(0.0);
        Self::new(self.x + (width + gap) * i, self.y, width, self.height)
    }

    /// A `width` by `height` rectangle centred in this one.
    ///
    /// ```
    /// use aurea_raster::geometry::rect::Rect;
    ///
    /// let page = Rect::new(0.0, 0.0, 10.0, 10.0);
    /// assert_eq!(page.centered(4.0, 2.0), Rect::new(3.0, 4.0, 4.0, 2.0));
    /// ```
    pub fn centered(self, width: f32, height: f32) -> Self {
        let c = self.center();
        Self::new(c.x - width / 2.0, c.y - height / 2.0, width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_leaves_the_gap_between() {
        let r = Rect::new(0.0, 0.0, 100.0, 40.0);
        let (left, rest) = r.split_left(30.0, 10.0);
        assert_eq!(left, Rect::new(0.0, 0.0, 30.0, 40.0));
        assert_eq!(rest, Rect::new(40.0, 0.0, 60.0, 40.0));
        let (bar, body) = r.split_top(10.0, 5.0);
        assert_eq!(bar.height + 5.0 + body.height, 40.0);
        let (end, before) = r.split_right(200.0, 4.0);
        assert_eq!((end.width, before.width), (100.0, 0.0));
    }

    #[test]
    fn splitting_a_negative_rect_saturates() {
        let r = Rect::new(5.0, 5.0, -10.0, -10.0);
        assert_eq!(r.split_left(4.0, 2.0).0.width, 0.0);
        assert_eq!(r.split_right(4.0, 2.0).0.width, 0.0);
        assert_eq!(r.split_top(4.0, 2.0).0.height, 0.0);
        assert_eq!(r.split_bottom(4.0, 2.0).0.height, 0.0);
    }

    #[test]
    fn f64_constructors_narrow() {
        assert_eq!(Point::from_f64(1.5, 2.0), Point::new(1.5, 2.0));
        let r = Rect::from_f64(1.0, 2.0, 3.0, 4.0);
        assert_eq!(r, Rect::new(1.0, 2.0, 3.0, 4.0));
    }

    #[test]
    fn columns_share_the_width() {
        let r = Rect::new(10.0, 0.0, 100.0, 20.0);
        assert_eq!(r.column(0, 3, 5.0), Rect::new(10.0, 0.0, 30.0, 20.0));
        assert_eq!(r.column(2, 3, 5.0).right(), r.right());
        assert_eq!(r.column(9, 3, 5.0), r.column(2, 3, 5.0));
    }

    #[test]
    fn inset_and_center() {
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(r.inset(2.0), Rect::new(2.0, 2.0, 6.0, 6.0));
        assert_eq!(r.inset(8.0).width, 0.0);
        assert_eq!(r.centered(4.0, 2.0), Rect::new(3.0, 4.0, 4.0, 2.0));
    }

    #[test]
    fn a_rect_knows_its_far_edges() {
        let r = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert_eq!(r.right(), 40.0);
        assert_eq!(r.bottom(), 60.0);
    }

    #[test]
    fn from_points_keeps_the_corners_as_given() {
        let r = Rect::from_points(Point::new(1.0, 2.0), Point::new(5.0, 8.0));
        assert_eq!(r, Rect::new(1.0, 2.0, 4.0, 6.0));
    }

    #[test]
    fn contains_includes_the_edges() {
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(r.contains(Point::new(0.0, 0.0)));
        assert!(r.contains(Point::new(10.0, 10.0)));
        assert!(!r.contains(Point::new(10.1, 5.0)));
    }

    #[test]
    fn touching_rects_do_not_intersect() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(10.0, 0.0, 10.0, 10.0);
        assert!(!a.intersects(b));
        assert_eq!(a.intersection(b), None);
    }

    #[test]
    fn overlapping_rects_share_an_area() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert!(a.intersects(b));
        assert_eq!(a.intersection(b), Some(Rect::new(5.0, 5.0, 5.0, 5.0)));
    }

    #[test]
    fn union_covers_both() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(20.0, 20.0, 5.0, 5.0);
        assert_eq!(a.union(b), Rect::new(0.0, 0.0, 25.0, 25.0));
    }

    #[test]
    fn union_with_an_empty_rect_is_the_other_one() {
        let a = Rect::new(50.0, 50.0, 10.0, 10.0);
        let empty = Rect::new(0.0, 0.0, 0.0, 0.0);
        assert_eq!(a.union(empty), a);
        assert_eq!(empty.union(a), a);
    }

    #[test]
    fn an_empty_rect_knows_it() {
        assert!(Rect::new(0.0, 0.0, 0.0, 10.0).is_empty());
        assert!(Rect::new(0.0, 0.0, 10.0, -1.0).is_empty());
        assert!(!Rect::new(0.0, 0.0, 1.0, 1.0).is_empty());
    }

    #[test]
    fn distance_between_points() {
        assert_eq!(Point::new(0.0, 0.0).distance_to(Point::new(3.0, 4.0)), 5.0);
    }
}
