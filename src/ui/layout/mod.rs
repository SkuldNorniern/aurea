//! Flex and grid layout: rects for a row of items from their sizes, ready to hand to widgets.
//!
//! The canvas UI is immediate and its widgets take a [`Rect`], so a layout is a plain two-step
//! call. Measure each item first (`Ui::measure`, an icon's size, a fixed width) and describe it
//! as an `Item`; then `layout` fills a reused `Layout` with one rect per item, in item order.
//! Nothing is kept between frames and a `Layout` that has settled allocates nothing.
//!
//! ```
//! use aurea::Rect;
//! use aurea::ui::layout::flex::{Flex, Item, Layout};
//!
//! let items = [
//!     Item::new().width(60.0).height(24.0),
//!     Item::new().height(24.0).grow(1.0),
//! ];
//! let mut layout = Layout::new();
//! Flex::row().gap(8.0).layout(Rect::new(0.0, 0.0, 200.0, 40.0), &items, &mut layout);
//! assert_eq!(layout[1].x, 68.0);
//! assert_eq!(layout[1].width, 132.0);
//! ```

pub mod flex;
pub mod grid;

/// Which way a row of things runs: side by side, or one above the other. Flex containers and dock
/// splits use it. Not `non_exhaustive`: a plane has these two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side: left to right, or right to left when the container is RTL.
    #[default]
    Row,
    /// One above the other, top to bottom.
    Column,
}

/// Slack when comparing sums of floats.
pub(crate) const EPS: f32 = 1e-3;

/// `value` held between `min` and `max`; `min` wins when they cross.
pub(crate) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.min(max).max(min)
}

#[cfg(test)]
mod tests {
    use crate::ui::Align;

    #[test]
    fn an_align_places_a_size_in_its_room() {
        assert_eq!(Align::Start.place(100.0, Some(20.0)), (0.0, 20.0));
        assert_eq!(Align::End.place(100.0, Some(20.0)), (80.0, 20.0));
        assert_eq!(Align::Center.place(100.0, Some(20.0)), (40.0, 20.0));
        assert_eq!(Align::Stretch.place(100.0, None), (0.0, 100.0));
        assert_eq!(Align::Stretch.place(100.0, Some(20.0)), (0.0, 20.0));
    }
}
