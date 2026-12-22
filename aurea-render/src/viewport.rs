//! A view onto larger content: scroll offset, its limits, and points mapped between view and
//! content.

use super::types::{Point, Rect, Size, Transform};

/// A visible area over content, scrolled by an offset kept within the content. Sizes and offsets
/// are logical pixels.
///
/// ```
/// use aurea_render::{Point, Viewport};
///
/// let mut view = Viewport::new((300.0, 200.0));
/// view.set_content_size((300.0, 1000.0));
/// view.scroll_by(Point::new(0.0, 1500.0));
/// assert_eq!(view.scroll_offset(), Point::new(0.0, 800.0));
/// ```
#[derive(Debug, Clone)]
pub struct Viewport {
    content_size: Size,
    viewport_size: Size,
    scroll_offset: Point,
    max_scroll: Point,
}

impl Viewport {
    /// A viewport of `size`, over content of the same size, at the top left.
    pub fn new(size: impl Into<Size>) -> Self {
        let size = size.into();
        Self {
            content_size: size,
            viewport_size: size,
            scroll_offset: Point::new(0.0, 0.0),
            max_scroll: Point::new(0.0, 0.0),
        }
    }

    /// Sets the size of the content being scrolled. Moves the offset back in if it is now past the
    /// end.
    pub fn set_content_size(&mut self, size: impl Into<Size>) {
        self.content_size = size.into();
        self.update_max_scroll();
    }

    /// Sets the size of the visible area. Moves the offset back in if it is now past the end.
    pub fn set_viewport_size(&mut self, size: impl Into<Size>) {
        self.viewport_size = size.into();
        self.update_max_scroll();
    }

    /// The visible area, at the origin of the viewport's own coordinates.
    pub fn viewport_rect(&self) -> Rect {
        Rect::new(
            0.0,
            0.0,
            self.viewport_size.width,
            self.viewport_size.height,
        )
    }

    /// The whole content, at the origin of content coordinates.
    pub fn content_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.content_size.width, self.content_size.height)
    }

    /// The part of the content that is visible, in content coordinates.
    pub fn visible_content_rect(&self) -> Rect {
        Rect::new(
            self.scroll_offset.x,
            self.scroll_offset.y,
            self.viewport_size.width,
            self.viewport_size.height,
        )
    }

    /// Scrolls by `delta`, clamped to the content.
    pub fn scroll_by(&mut self, delta: impl Into<Point>) {
        let delta = delta.into();
        self.scroll_to(Point::new(
            self.scroll_offset.x + delta.x,
            self.scroll_offset.y + delta.y,
        ));
    }

    /// Scrolls to `offset`, clamped to `0` through [`max_scroll`](Self::max_scroll). A NaN
    /// coordinate goes to 0.
    pub fn scroll_to(&mut self, offset: impl Into<Point>) {
        let offset = offset.into();
        // `max` then `min`, so a NaN lands on 0
        self.scroll_offset.x = offset.x.max(0.0).min(self.max_scroll.x);
        self.scroll_offset.y = offset.y.max(0.0).min(self.max_scroll.y);
    }

    /// The current offset of the visible area into the content.
    pub fn scroll_offset(&self) -> Point {
        self.scroll_offset
    }

    /// The largest offset: content size less viewport size, never below zero.
    pub fn max_scroll(&self) -> Point {
        self.max_scroll
    }

    /// The transform that moves content by the scroll offset, for drawing it scrolled.
    pub fn scroll_transform(&self) -> Transform {
        Transform::translate(-self.scroll_offset.x, -self.scroll_offset.y)
    }

    /// Maps a point in the viewport to the content under it.
    pub fn viewport_to_content(&self, point: Point) -> Point {
        Point::new(
            point.x + self.scroll_offset.x,
            point.y + self.scroll_offset.y,
        )
    }

    /// Maps a point in the content to where it sits in the viewport.
    pub fn content_to_viewport(&self, point: Point) -> Point {
        Point::new(
            point.x - self.scroll_offset.x,
            point.y - self.scroll_offset.y,
        )
    }

    /// Whether a content rect overlaps the visible area. Rects that only touch an edge do not
    /// count.
    pub fn is_visible(&self, rect: Rect) -> bool {
        let visible = self.visible_content_rect();
        rect.x + rect.width > visible.x
            && rect.x < visible.x + visible.width
            && rect.y + rect.height > visible.y
            && rect.y < visible.y + visible.height
    }

    /// The part of a content rect inside the visible area, or `None` when there is none.
    pub fn clip_to_visible(&self, rect: Rect) -> Option<Rect> {
        let visible = self.visible_content_rect();

        let x = rect.x.max(visible.x);
        let y = rect.y.max(visible.y);
        let right = (rect.x + rect.width).min(visible.x + visible.width);
        let bottom = (rect.y + rect.height).min(visible.y + visible.height);

        if right > x && bottom > y {
            Some(Rect::new(x, y, right - x, bottom - y))
        } else {
            None
        }
    }

    fn update_max_scroll(&mut self) {
        self.max_scroll.x = (self.content_size.width - self.viewport_size.width).max(0.0);
        self.max_scroll.y = (self.content_size.height - self.viewport_size.height).max(0.0);

        self.scroll_to(self.scroll_offset);
    }

    /// Whether the content is wider than the viewport.
    pub fn can_scroll_horizontal(&self) -> bool {
        self.max_scroll.x > 0.0
    }

    /// Whether the content is taller than the viewport.
    pub fn can_scroll_vertical(&self) -> bool {
        self.max_scroll.y > 0.0
    }

    /// The content size, as set by [`set_content_size`](Self::set_content_size).
    pub fn content_size(&self) -> Size {
        self.content_size
    }

    /// The visible area's size, as set by [`set_viewport_size`](Self::set_viewport_size).
    pub fn viewport_size(&self) -> Size {
        self.viewport_size
    }
}

#[cfg(test)]
mod tests {
    use super::{Point, Viewport};

    #[test]
    fn a_nan_offset_or_size_leaves_a_finite_offset() {
        let mut view = Viewport::new((10.0, 10.0));
        view.set_content_size((10.0, 100.0));
        view.scroll_to(Point::new(f32::NAN, f32::NAN));
        assert_eq!(view.scroll_offset(), (0.0, 0.0));
        view.set_content_size((f32::NAN, f32::NAN));
        view.scroll_by((1.0, 1.0));
        assert_eq!(view.scroll_offset(), (0.0, 0.0));
    }
}
