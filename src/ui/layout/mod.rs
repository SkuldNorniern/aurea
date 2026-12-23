//! Flex and grid layout: rects for a row of items from their sizes, ready to hand to widgets.
//!
//! The canvas UI is immediate and its widgets take a [`Rect`](crate::Rect), so a layout is a plain two-step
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

pub use aurea_foundation::Axis;

/// Slack when comparing sums of floats.
pub(crate) const EPS: f32 = 1e-3;

/// `value` held between `min` and `max`; `min` wins when they cross.
pub(crate) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.min(max).max(min)
}

/// NaN and infinity count as zero, so a layout's rects stay finite.
pub(crate) fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use crate::Rect;

    use crate::ui::layout::{flex, grid};

    #[test]
    fn nan_and_infinite_sizes_and_gaps_still_give_finite_rects() {
        let room = Rect::new(0.0, 0.0, 100.0, 100.0);
        let finite = |r: &Rect| [r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite());
        for bad in [f32::NAN, f32::INFINITY] {
            let item = flex::Item::sized(bad, bad)
                .grow(bad)
                .shrink(bad)
                .basis(flex::Basis::Px(bad))
                .min(bad, bad);
            let mut out = flex::Layout::new();
            flex::Flex::row()
                .gap(bad)
                .layout(room, &[item, flex::Item::new()], &mut out);
            assert!(out.rects().iter().all(finite), "flex {bad}");
            let endless = Rect::new(0.0, 0.0, bad, bad);
            let item = flex::Item::sized(10.0, 10.0).grow(1.0).shrink(1.0);
            for flex in [flex::Flex::row(), flex::Flex::column()] {
                flex.layout(endless, &[item], &mut out);
                assert!(out.rects().iter().all(finite), "flex in {bad}");
            }

            let tracks = [grid::Track::px(bad), grid::Track::fr(bad)];
            let mut out = grid::Layout::new();
            grid::Grid::new(&tracks, &tracks).gap(bad).layout(
                room,
                &[grid::Item::sized(bad, bad), grid::Item::new()],
                &mut out,
            );
            assert!(out.rects().iter().all(finite), "grid {bad}");
            let tracks = [grid::Track::fr(1.0)];
            let grid = grid::Grid::new(&tracks, &tracks);
            grid.layout(endless, &[grid::Item::new()], &mut out);
            assert!(out.rects().iter().all(finite), "grid in {bad}");
        }
    }
}
