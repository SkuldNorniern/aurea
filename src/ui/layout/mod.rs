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
//! assert_eq!(layout.rects()[1].x, 68.0);
//! assert_eq!(layout.rects()[1].width, 132.0);
//! ```

pub mod flex;
pub mod grid;

/// Slack when comparing sums of floats.
pub(crate) const EPS: f32 = 1e-3;

/// How an item sits in the room its line or cells give it across one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fit {
    /// At the start.
    #[default]
    Start,
    /// At the end.
    End,
    /// In the middle.
    Center,
    /// Fills it, when the item has no size of its own on this axis.
    Stretch,
}

impl Fit {
    /// Offset and size of an item of `size` in `room`. Without a size only `Stretch` has any.
    pub(crate) fn place(self, room: f32, size: Option<f32>) -> (f32, f32) {
        let size = match (self, size) {
            (Self::Stretch, None) => room,
            (_, size) => size.unwrap_or(0.0),
        };
        let offset = match self {
            Self::Start | Self::Stretch => 0.0,
            Self::End => room - size,
            Self::Center => (room - size) * 0.5,
        };
        (offset, size)
    }
}

/// `value` held between `min` and `max`; `min` wins when they cross.
pub(crate) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.min(max).max(min)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fit_places_a_size_in_its_room() {
        assert_eq!(Fit::Start.place(100.0, Some(20.0)), (0.0, 20.0));
        assert_eq!(Fit::End.place(100.0, Some(20.0)), (80.0, 20.0));
        assert_eq!(Fit::Center.place(100.0, Some(20.0)), (40.0, 20.0));
        assert_eq!(Fit::Stretch.place(100.0, None), (0.0, 100.0));
        assert_eq!(Fit::Stretch.place(100.0, Some(20.0)), (0.0, 20.0));
    }
}
