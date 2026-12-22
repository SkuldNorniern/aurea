//! A row or column of items that grow, shrink and wrap, after CSS flexbox.
//!
//! Items state the size they want; the layout settles each against the room. It is one pass with
//! no state between frames: measure the items, call [`Flex::layout`], draw each widget in its rect.
//! Left out: baseline alignment (the UI has no text baseline to align on), `align-content`
//! (wrapped lines pack at the start), `wrap-reverse` and `order`.
//!
//! ```
//! use aurea::Rect;
//! use aurea::ui::Align;
//! use aurea::ui::layout::flex::{Basis, Flex, Item, Justify, Layout};
//!
//! let items = [
//!     Item::new().width(80.0).height(24.0),
//!     Item::new().height(24.0).grow(1.0).basis(Basis::Px(40.0)),
//!     Item::new().width(80.0).height(24.0).align(Align::End),
//! ];
//! let mut layout = Layout::new();
//! Flex::row()
//!     .wrap()
//!     .gap(8.0)
//!     .justify(Justify::SpaceBetween)
//!     .align(Align::Center)
//!     .layout(Rect::new(0.0, 0.0, 300.0, 60.0), &items, &mut layout);
//! for rect in layout.rects() {
//!     // Button::new("..").show(ui, id, *rect)?;
//!     # let _ = rect;
//! }
//! ```

mod resolve;

use self::resolve::{Slot, resolve};
use super::{Axis, EPS, clamp, finite};
use crate::render::{Rect, Size};
use crate::ui::Align;
use std::ops::Index;

/// How a line's leftover room is spread along the main axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Justify {
    /// Items pack at the start.
    #[default]
    Start,
    /// Items pack at the end.
    End,
    /// Items pack in the middle.
    Center,
    /// First and last at the edges, the room between the rest.
    SpaceBetween,
    /// Equal room around each item, so half of it at the edges.
    SpaceAround,
    /// Equal room between items and at the edges.
    SpaceEvenly,
}

/// An item's size on the main axis before it grows or shrinks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Basis {
    /// The item's own width or height.
    #[default]
    Auto,
    /// This many pixels.
    Px(f32),
    /// This fraction of the container's main size, 0 to 1.
    Fraction(f32),
}

/// One item to lay out: the size it wants and how it flexes.
///
/// A width or height left out is auto: it is 0 as a main size and stretches across the line as a
/// cross size, unless the item aligns otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Item {
    pub(crate) width: Option<f32>,
    pub(crate) height: Option<f32>,
    pub(crate) grow: f32,
    pub(crate) shrink: f32,
    pub(crate) basis: Basis,
    pub(crate) min: (f32, f32),
    pub(crate) max: (f32, f32),
    pub(crate) align: Option<Align>,
}

impl Default for Item {
    fn default() -> Self {
        Self::new()
    }
}

impl Item {
    /// An item with no size that neither grows nor holds back from shrinking (shrink 1, as CSS).
    pub const fn new() -> Self {
        Self {
            width: None,
            height: None,
            grow: 0.0,
            shrink: 1.0,
            basis: Basis::Auto,
            min: (0.0, 0.0),
            max: (f32::INFINITY, f32::INFINITY),
            align: None,
        }
    }

    /// An item of `width` by `height`.
    pub const fn sized(width: f32, height: f32) -> Self {
        let mut item = Self::new();
        item.width = Some(width);
        item.height = Some(height);
        item
    }

    /// Sets the width.
    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Sets the height.
    #[must_use]
    pub const fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// Share of the free room this item takes, against the other items' grow.
    #[must_use]
    pub const fn grow(mut self, grow: f32) -> Self {
        self.grow = grow;
        self
    }

    /// Share of the overflow this item gives up, weighted by its size.
    #[must_use]
    pub const fn shrink(mut self, shrink: f32) -> Self {
        self.shrink = shrink;
        self
    }

    /// Its main size before growing or shrinking.
    #[must_use]
    pub const fn basis(mut self, basis: Basis) -> Self {
        self.basis = basis;
        self
    }

    /// Smallest width and height it shrinks to.
    #[must_use]
    pub const fn min(mut self, width: f32, height: f32) -> Self {
        self.min = (width, height);
        self
    }

    /// Largest width and height it grows to.
    #[must_use]
    pub const fn max(mut self, width: f32, height: f32) -> Self {
        self.max = (width, height);
        self
    }

    /// Where it sits across its line, in place of the container's.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }
}

/// A flex container: which way it runs, whether it wraps, and how it spaces and aligns.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Flex {
    direction: Axis,
    wrap: bool,
    reverse: bool,
    rtl: bool,
    row_gap: f32,
    column_gap: f32,
    justify: Justify,
    align: Align,
}

impl Flex {
    /// Items side by side.
    pub const fn row() -> Self {
        Self::new(Axis::Row)
    }

    /// Items stacked.
    pub const fn column() -> Self {
        Self::new(Axis::Column)
    }

    /// Items along `axis`, for code that picks the axis at run time.
    pub const fn new(direction: Axis) -> Self {
        Self {
            direction,
            wrap: false,
            reverse: false,
            rtl: false,
            row_gap: 0.0,
            column_gap: 0.0,
            justify: Justify::Start,
            align: Align::Stretch,
        }
    }

    /// Breaks into more lines where the main size would overflow.
    #[must_use]
    pub const fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }

    /// Runs the main axis backwards.
    #[must_use]
    pub const fn reverse(mut self) -> Self {
        self.reverse = true;
        self
    }

    /// Lays out right to left: a row starts at the right, a column's lines and its start edge
    /// do too.
    #[must_use]
    pub const fn rtl(mut self) -> Self {
        self.rtl = true;
        self
    }

    /// Space between items and between lines.
    #[must_use]
    pub const fn gap(mut self, gap: f32) -> Self {
        self.row_gap = gap;
        self.column_gap = gap;
        self
    }

    /// Space between rows.
    #[must_use]
    pub const fn row_gap(mut self, gap: f32) -> Self {
        self.row_gap = gap;
        self
    }

    /// Space between columns.
    #[must_use]
    pub const fn column_gap(mut self, gap: f32) -> Self {
        self.column_gap = gap;
        self
    }

    /// How leftover room on the main axis is spread.
    #[must_use]
    pub const fn justify(mut self, justify: Justify) -> Self {
        self.justify = justify;
        self
    }

    /// Where items sit across their line, unless an item says otherwise.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Fills `out` with one rect per item of `items`, laid out in `rect`. A NaN or infinite size,
    /// gap, factor or minimum of the items or the container counts as zero.
    pub fn layout(&self, rect: Rect, items: &[Item], out: &mut Layout) {
        out.rects.clear();
        out.slots.clear();
        out.lines.clear();
        out.extent = Size::default();
        if items.is_empty() {
            return;
        }
        let col = self.direction == Axis::Column;
        let (room, cross_room) = pick(col, rect.width, rect.height);
        let (gap, cross_gap) = pick(col, finite(self.column_gap), finite(self.row_gap));
        out.slots
            .extend(items.iter().map(|item| Slot::of(item, col, room)));
        self.break_lines(out, room, gap);
        let axes = Axes {
            col,
            room,
            cross_room,
            gap,
            origin: rect,
        };
        let mut cross_at = 0.0;
        for line in 0..out.lines.len() {
            let Line { start, end } = out.lines[line];
            let line_cross = self.fill_line(&axes, cross_at, &items[start..end], out, start);
            cross_at += line_cross + cross_gap;
        }
    }

    /// Resolves and places the items of the line that starts at `start`; its cross size.
    fn fill_line(
        &self,
        axes: &Axes,
        cross_at: f32,
        items: &[Item],
        out: &mut Layout,
        start: usize,
    ) -> f32 {
        let Axes {
            col,
            room,
            cross_room,
            gap,
            origin,
        } = *axes;
        let slots = &mut out.slots[start..start + items.len()];
        let gaps = gap * (slots.len() - 1) as f32;
        resolve(slots, items, room, gaps);
        let line_cross = if self.wrap {
            slots
                .iter()
                .map(|s| clamp(s.cross.unwrap_or(0.0), s.min_cross, s.max_cross))
                .fold(0.0, f32::max)
        } else {
            cross_room
        };
        let free = room - gaps - slots.iter().map(|s| s.main).sum::<f32>();
        let (lead, between) = spread(self.justify, free, slots.len());
        let flip_main = self.reverse != (self.rtl && !col);
        let flip_cross = self.rtl && col;
        let mut main_at = lead;
        for (slot, item) in slots.iter().zip(items) {
            let fit = item.align.unwrap_or(self.align);
            let want = if fit == Align::Stretch && slot.cross.is_none() {
                line_cross
            } else {
                slot.cross.unwrap_or(0.0)
            };
            let size = clamp(want, slot.min_cross, slot.max_cross);
            let (offset, size) = fit.place(line_cross, Some(size));
            let (mut m, mut c) = (main_at, cross_at + offset);
            if flip_main {
                m = room - m - slot.main;
            }
            if flip_cross {
                c = cross_room - c - size;
            }
            let (x, y, w, h) = if col {
                (c, m, size, slot.main)
            } else {
                (m, c, slot.main, size)
            };
            out.extent.width = f32::max(out.extent.width, x + w);
            out.extent.height = f32::max(out.extent.height, y + h);
            out.rects.push(Rect::new(origin.x + x, origin.y + y, w, h));
            main_at += slot.main + gap + between;
        }
        line_cross
    }

    /// Splits the slots into lines: all in one, or as many as the wrap needs.
    fn break_lines(&self, out: &mut Layout, room: f32, gap: f32) {
        let mut start = 0;
        let mut sum = 0.0;
        for (at, slot) in out.slots.iter().enumerate() {
            if at == start {
                sum = slot.hyp;
                continue;
            }
            let next = sum + gap + slot.hyp;
            if self.wrap && next > room + EPS {
                out.lines.push(Line { start, end: at });
                start = at;
                sum = slot.hyp;
            } else {
                sum = next;
            }
        }
        out.lines.push(Line {
            start,
            end: out.slots.len(),
        });
    }
}

/// `(main, cross)` of a width and a height.
fn pick<T>(col: bool, width: T, height: T) -> (T, T) {
    if col {
        (height, width)
    } else {
        (width, height)
    }
}

/// What a line needs to know of the container.
#[derive(Clone, Copy)]
struct Axes {
    col: bool,
    room: f32,
    cross_room: f32,
    gap: f32,
    origin: Rect,
}

/// Room before the first item and extra room after each, for `free` room among `count` items.
fn spread(justify: Justify, free: f32, count: usize) -> (f32, f32) {
    let n = count as f32;
    match justify {
        Justify::Start => (0.0, 0.0),
        Justify::End => (free, 0.0),
        Justify::Center => (free * 0.5, 0.0),
        Justify::SpaceBetween if free > 0.0 && count > 1 => (0.0, free / (n - 1.0)),
        Justify::SpaceBetween => (0.0, 0.0),
        Justify::SpaceAround if free > 0.0 => (free / n * 0.5, free / n),
        Justify::SpaceEvenly if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        Justify::SpaceAround | Justify::SpaceEvenly => (free * 0.5, 0.0),
    }
}

#[derive(Clone, Copy, Debug)]
struct Line {
    start: usize,
    end: usize,
}

/// Where a layout put the items. Keep one and reuse it every frame: once its buffers have grown
/// to the items, a layout allocates nothing.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    rects: Vec<Rect>,
    slots: Vec<Slot>,
    lines: Vec<Line>,
    extent: Size,
}

impl Layout {
    /// An empty layout.
    pub const fn new() -> Self {
        Self {
            rects: Vec::new(),
            slots: Vec::new(),
            lines: Vec::new(),
            extent: Size::new(0.0, 0.0),
        }
    }

    /// The rect of each item, in the order the items were given.
    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    /// Width and height the items span from the container's corner, past it when they overflow.
    pub fn extent(&self) -> Size {
        self.extent
    }

    /// How many lines the items broke into.
    pub fn lines(&self) -> usize {
        self.lines.len()
    }
}

impl Index<usize> for Layout {
    type Output = Rect;

    /// The rect of item `index`.
    fn index(&self, index: usize) -> &Rect {
        &self.rects[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0.0, 0.0, 300.0, 40.0);

    fn run(flex: Flex, rect: Rect, items: &[Item]) -> Layout {
        let mut layout = Layout::new();
        flex.layout(rect, items, &mut layout);
        layout
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn space_between_puts_the_first_and_last_at_the_edges() {
        let items = [Item::sized(40.0, 20.0); 3];
        let l = run(Flex::row().justify(Justify::SpaceBetween), AREA, &items);
        let r = l.rects();
        assert!(near(r[0].x, 0.0));
        assert!(near(r[2].x + r[2].width, 300.0));
        assert!(near(r[1].x, 130.0), "the middle one halfway");
    }

    #[test]
    fn grow_splits_the_free_space_by_the_ratio() {
        let items = [
            Item::new().width(50.0).grow(1.0),
            Item::new().width(50.0).grow(3.0),
            Item::sized(100.0, 10.0),
        ];
        let l = run(Flex::row(), AREA, &items);
        let r = l.rects();
        assert!(near(r[0].width, 50.0 + 25.0));
        assert!(near(r[1].width, 50.0 + 75.0));
        assert!(near(r[2].x, 200.0));
    }

    #[test]
    fn shrink_honours_min_sizes() {
        let items = [
            Item::sized(200.0, 10.0).min(180.0, 0.0),
            Item::sized(200.0, 10.0),
        ];
        let l = run(Flex::row(), AREA, &items);
        let r = l.rects();
        assert!(near(r[0].width, 180.0), "stopped at its min");
        assert!(near(r[1].width, 120.0), "the other gave up the rest");
    }

    #[test]
    fn wrap_breaks_lines_when_the_main_size_overflows() {
        let items = [Item::sized(100.0, 20.0); 5];
        let l = run(
            Flex::row().wrap().gap(10.0),
            Rect::new(0.0, 0.0, 330.0, 200.0),
            &items,
        );
        let r = l.rects();
        assert_eq!(l.lines(), 2);
        assert!(near(r[2].x, 220.0), "three fit in 330 with gaps");
        assert!(near(r[3].x, 0.0));
        assert!(near(r[3].y, 30.0), "a line and a gap down");
    }

    #[test]
    fn stretch_fills_the_line_and_center_does_not() {
        let items = [
            Item::new().width(10.0),
            Item::sized(10.0, 10.0).align(Align::Center),
        ];
        let l = run(Flex::row(), AREA, &items);
        assert!(near(l.rects()[0].height, 40.0));
        assert!(near(l.rects()[1].y, 15.0));
    }

    #[test]
    fn a_column_runs_down_and_rtl_starts_a_row_at_the_right() {
        let items = [Item::sized(30.0, 10.0), Item::sized(30.0, 10.0)];
        let c = run(Flex::column().gap(5.0), AREA, &items);
        assert!(near(c.rects()[1].y, 15.0));
        let r = run(Flex::row().rtl(), AREA, &items);
        assert!(near(r.rects()[0].x, 270.0));
        assert!(near(r.rects()[1].x, 240.0));
    }

    #[test]
    fn basis_as_a_fraction_of_the_container() {
        let items = [Item::new().basis(Basis::Fraction(0.25)).height(5.0)];
        let l = run(Flex::row(), AREA, &items);
        assert!(near(l.rects()[0].width, 75.0));
    }
}
