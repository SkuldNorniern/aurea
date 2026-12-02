//! A view onto larger content: scroll offset, its limits, and points mapped between view and
//! content.

use super::types::{Point, Rect, Transform};

/// A visible area of `viewport_size` over content of `content_size`, scrolled by an offset kept
/// within the content. Sizes and offsets are logical pixels.
///
/// ```
/// use aurea_render::Viewport;
///
/// let mut view = Viewport::new(300.0, 200.0);
/// view.set_content_size(300.0, 1000.0);
/// view.scroll_by(0.0, 1500.0);
/// assert_eq!(view.scroll_offset(), (0.0, 800.0));
/// ```
#[derive(Debug, Clone)]
pub struct Viewport {
    content_size: (f32, f32),
    viewport_size: (f32, f32),
    scroll_offset: (f32, f32),
    max_scroll: (f32, f32),
}

impl Viewport {
    /// A viewport of `viewport_width` by `viewport_height`, over content of the same size, at the
    /// top left.
    pub fn new(viewport_width: f32, viewport_height: f32) -> Self {
        Self {
            content_size: (viewport_width, viewport_height),
            viewport_size: (viewport_width, viewport_height),
            scroll_offset: (0.0, 0.0),
            max_scroll: (0.0, 0.0),
        }
    }

    /// Sets the size of the content being scrolled. Moves the offset back in if it is now past the
    /// end.
    pub fn set_content_size(&mut self, width: f32, height: f32) {
        self.content_size = (width, height);
        self.update_max_scroll();
    }

    /// Sets the size of the visible area. Moves the offset back in if it is now past the end.
    pub fn set_viewport_size(&mut self, width: f32, height: f32) {
        self.viewport_size = (width, height);
        self.update_max_scroll();
    }

    /// The visible area, at the origin of the viewport's own coordinates.
    pub fn viewport_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.viewport_size.0, self.viewport_size.1)
    }

    /// The whole content, at the origin of content coordinates.
    pub fn content_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.content_size.0, self.content_size.1)
    }

    /// The part of the content that is visible, in content coordinates.
    pub fn visible_content_rect(&self) -> Rect {
        Rect::new(
            self.scroll_offset.0,
            self.scroll_offset.1,
            self.viewport_size.0,
            self.viewport_size.1,
        )
    }

    /// Scrolls by `(dx, dy)`, clamped to the content.
    pub fn scroll_by(&mut self, dx: f32, dy: f32) {
        self.scroll_to(self.scroll_offset.0 + dx, self.scroll_offset.1 + dy);
    }

    /// Scrolls to `(x, y)`, clamped to `0` through [`max_scroll`](Self::max_scroll).
    pub fn scroll_to(&mut self, x: f32, y: f32) {
        self.scroll_offset.0 = x.clamp(0.0, self.max_scroll.0);
        self.scroll_offset.1 = y.clamp(0.0, self.max_scroll.1);
    }

    /// The current offset of the visible area into the content.
    pub fn scroll_offset(&self) -> (f32, f32) {
        self.scroll_offset
    }

    /// The largest offset: content size less viewport size, never below zero.
    pub fn max_scroll(&self) -> (f32, f32) {
        self.max_scroll
    }

    /// The transform that moves content by the scroll offset, for drawing it scrolled.
    pub fn scroll_transform(&self) -> Transform {
        Transform::translate(-self.scroll_offset.0, -self.scroll_offset.1)
    }

    /// Maps a point in the viewport to the content under it.
    pub fn viewport_to_content(&self, point: Point) -> Point {
        Point::new(
            point.x + self.scroll_offset.0,
            point.y + self.scroll_offset.1,
        )
    }

    /// Maps a point in the content to where it sits in the viewport.
    pub fn content_to_viewport(&self, point: Point) -> Point {
        Point::new(
            point.x - self.scroll_offset.0,
            point.y - self.scroll_offset.1,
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
        self.max_scroll.0 = (self.content_size.0 - self.viewport_size.0).max(0.0);
        self.max_scroll.1 = (self.content_size.1 - self.viewport_size.1).max(0.0);

        self.scroll_to(self.scroll_offset.0, self.scroll_offset.1);
    }

    /// Whether the content is wider than the viewport.
    pub fn can_scroll_horizontal(&self) -> bool {
        self.max_scroll.0 > 0.0
    }

    /// Whether the content is taller than the viewport.
    pub fn can_scroll_vertical(&self) -> bool {
        self.max_scroll.1 > 0.0
    }

    /// The content size, as set by [`set_content_size`](Self::set_content_size).
    pub fn content_size(&self) -> (f32, f32) {
        self.content_size
    }

    /// The visible area's size, as set by [`set_viewport_size`](Self::set_viewport_size).
    pub fn viewport_size(&self) -> (f32, f32) {
        self.viewport_size
    }
}
