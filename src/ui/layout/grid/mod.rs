//! Rows and columns of tracks with items placed in their cells, after CSS grid.
//!
//! Tracks are fixed (`px`), share what is left (`fr`), follow their items (`auto`) or sit
//! between two bounds (`minmax`). Items name their cells or flow into the next free ones, row by
//! row. Like [`flex`](super::flex) it is one pass with no state between frames; an item's width
//! and height, measured by the caller, are what `auto` tracks follow.
//! Left out: named lines and areas, `dense` flow, `align-content` (tracks fill the rect or pack
//! at the start), `minmax(auto, ..)` (a minimum is px) and items spanning only `fr` tracks
//! asking those tracks for room. An `fr` track's own minimum is 0.
//!
//! ```
//! use aurea::Rect;
//! use aurea::ui::layout::grid::{Grid, Item, Layout, Track};
//!
//! let items = [
//!     Item::new().span(2, 1).height(30.0),
//!     Item::new().width(40.0).height(20.0),
//!     Item::new().at(1, 1).height(20.0),
//! ];
//! let mut layout = Layout::new();
//! Grid::new(&[Track::px(80.0), Track::fr(1.0)], &[Track::auto(), Track::auto()])
//!     .gap(4.0)
//!     .layout(Rect::new(0.0, 0.0, 200.0, 100.0), &items, &mut layout);
//! assert_eq!(layout.rects()[0].width, 200.0);
//! assert_eq!(layout.rects()[2].x, 84.0);
//! ```

mod place;
mod tracks;

use self::place::{Cell, Taken, place};
use self::tracks::{Ask, Tr, size};
use crate::render::{Rect, Size};
use crate::ui::Align;
use crate::ui::layout::finite;
use std::ops::Index;

/// How big one row or column is.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Track {
    /// This many pixels.
    Px(f32),
    /// This share of what the other tracks leave.
    Fr(f32),
    /// As big as its items, and the room left over if no track is `fr`.
    Auto,
    /// At least the first, at most the second.
    MinMax(f32, Limit),
}

impl Track {
    /// A track of `px` pixels.
    pub const fn px(px: f32) -> Self {
        Self::Px(px)
    }

    /// A track of `fr` shares of the free room.
    pub const fn fr(fr: f32) -> Self {
        Self::Fr(fr)
    }

    /// A track that follows its items.
    pub const fn auto() -> Self {
        Self::Auto
    }

    /// A track of at least `min` pixels and at most `max`.
    pub const fn minmax(min: f32, max: Limit) -> Self {
        Self::MinMax(min, max)
    }
}

/// The upper bound of a [`Track::MinMax`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Limit {
    /// No more than this many pixels.
    Px(f32),
    /// As big as its items, and the free room.
    Auto,
    /// This share of the free room.
    Fr(f32),
}

/// One item to place: its cells and the size it wants in them.
///
/// A width or height left out is auto: the item fills its cells on that axis when it stretches, and
/// asks the track for nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Item {
    pub(crate) col: Option<usize>,
    pub(crate) row: Option<usize>,
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    pub(crate) width: Option<f32>,
    pub(crate) height: Option<f32>,
    pub(crate) justify: Option<Align>,
    pub(crate) align: Option<Align>,
}

impl Default for Item {
    fn default() -> Self {
        Self::new()
    }
}

impl Item {
    /// An item that flows into the next free cell.
    pub const fn new() -> Self {
        Self {
            col: None,
            row: None,
            cols: 1,
            rows: 1,
            width: None,
            height: None,
            justify: None,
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

    /// Pins it to this column and row, counted from 0.
    #[must_use]
    pub const fn at(mut self, col: usize, row: usize) -> Self {
        self.col = Some(col);
        self.row = Some(row);
        self
    }

    /// Pins it to this column; the row is the next one it fits in.
    #[must_use]
    pub const fn col(mut self, col: usize) -> Self {
        self.col = Some(col);
        self
    }

    /// Pins it to this row; the column is the first free one.
    #[must_use]
    pub const fn row(mut self, row: usize) -> Self {
        self.row = Some(row);
        self
    }

    /// How many columns and rows it covers.
    #[must_use]
    pub const fn span(mut self, cols: usize, rows: usize) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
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

    /// Where it sits across its cells horizontally, in place of the grid's.
    #[must_use]
    pub const fn justify(mut self, align: Align) -> Self {
        self.justify = Some(align);
        self
    }

    /// Where it sits across its cells vertically, in place of the grid's.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }
}

/// A grid container: its tracks, gaps and how items sit in their cells.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Grid<'a> {
    columns: &'a [Track],
    rows: &'a [Track],
    auto_column: Track,
    auto_row: Track,
    row_gap: f32,
    column_gap: f32,
    justify: Align,
    align: Align,
    rtl: bool,
}

impl<'a> Grid<'a> {
    /// A grid of these column and row tracks. More rows appear as items need them.
    pub const fn new(columns: &'a [Track], rows: &'a [Track]) -> Self {
        Self {
            columns,
            rows,
            auto_column: Track::Auto,
            auto_row: Track::Auto,
            row_gap: 0.0,
            column_gap: 0.0,
            justify: Align::Stretch,
            align: Align::Stretch,
            rtl: false,
        }
    }

    /// The track of a column or row that items need beyond the declared ones.
    #[must_use]
    pub const fn implicit(mut self, column: Track, row: Track) -> Self {
        self.auto_column = column;
        self.auto_row = row;
        self
    }

    /// Space between rows and between columns.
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

    /// Where items sit across their cells horizontally, unless an item says otherwise.
    #[must_use]
    pub const fn justify(mut self, align: Align) -> Self {
        self.justify = align;
        self
    }

    /// Where items sit across their cells vertically, unless an item says otherwise.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Lays out right to left: the first column is the rightmost.
    #[must_use]
    pub const fn rtl(mut self) -> Self {
        self.rtl = true;
        self
    }

    /// Fills `out` with one rect per item of `items`, laid out in `rect`. A NaN or infinite size,
    /// gap or track counts as zero.
    pub fn layout(&self, rect: Rect, items: &[Item], out: &mut Layout) {
        out.rects.clear();
        let (column_gap, row_gap) = (finite(self.column_gap), finite(self.row_gap));
        let width = |i: &Item| i.width.filter(|v| v.is_finite());
        let height = |i: &Item| i.height.filter(|v| v.is_finite());
        let (cols, rows) = place(
            items,
            (self.columns.len(), self.rows.len()),
            &mut out.taken,
            &mut out.cells,
        );
        build(&mut out.cols, self.columns, self.auto_column, cols);
        build(&mut out.rows, self.rows, self.auto_row, rows);
        asks(&mut out.asks, items, &out.cells, width, true);
        size(&mut out.cols, &out.asks, rect.width, column_gap);
        asks(&mut out.asks, items, &out.cells, height, false);
        size(&mut out.rows, &out.asks, rect.height, row_gap);
        offsets(&mut out.cols, column_gap);
        offsets(&mut out.rows, row_gap);
        for (item, cell) in items.iter().zip(&out.cells) {
            let (x, w) = span(&out.cols, cell.col, cell.cols);
            let (y, h) = span(&out.rows, cell.row, cell.rows);
            let (dx, w) = item.justify.unwrap_or(self.justify).place(w, width(item));
            let (dy, h) = item.align.unwrap_or(self.align).place(h, height(item));
            let mut x = x + dx;
            if self.rtl {
                x = rect.width - x - w;
            }
            out.rects.push(Rect::new(rect.x + x, rect.y + y + dy, w, h));
        }
        out.extent = Size::new(
            out.cols.last().map_or(0.0, |t| t.at + t.size),
            out.rows.last().map_or(0.0, |t| t.at + t.size),
        );
    }
}

fn build(out: &mut Vec<Tr>, declared: &[Track], implicit: Track, count: usize) {
    out.clear();
    out.extend((0..count).map(|i| Tr::new(declared.get(i).copied().unwrap_or(implicit))));
}

/// The asks of the items that have a size on one axis, narrowest span first.
fn asks(
    out: &mut Vec<Ask>,
    items: &[Item],
    cells: &[Cell],
    of: impl Fn(&Item) -> Option<f32>,
    horizontal: bool,
) {
    out.clear();
    for (item, cell) in items.iter().zip(cells) {
        if let Some(size) = of(item) {
            let (start, span) = if horizontal {
                (cell.col, cell.cols)
            } else {
                (cell.row, cell.rows)
            };
            out.push(Ask { start, span, size });
        }
    }
    out.sort_unstable_by_key(|a| a.span);
}

fn offsets(tracks: &mut [Tr], gap: f32) {
    let mut at = 0.0;
    for t in tracks {
        t.at = at;
        at += t.size + gap;
    }
}

/// Start and length of `count` tracks from `first`, gaps between them included.
fn span(tracks: &[Tr], first: usize, count: usize) -> (f32, f32) {
    let last = &tracks[first + count - 1];
    (tracks[first].at, last.at + last.size - tracks[first].at)
}

/// Where a layout put the items. Keep one and reuse it every frame: once its buffers have grown
/// to the items, a layout allocates nothing.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    rects: Vec<Rect>,
    cells: Vec<Cell>,
    taken: Taken,
    cols: Vec<Tr>,
    rows: Vec<Tr>,
    asks: Vec<Ask>,
    extent: Size,
}

impl Layout {
    /// An empty layout.
    pub const fn new() -> Self {
        Self {
            rects: Vec::new(),
            cells: Vec::new(),
            taken: Taken::new(),
            cols: Vec::new(),
            rows: Vec::new(),
            asks: Vec::new(),
            extent: Size::new(0.0, 0.0),
        }
    }

    /// The rect of each item, in the order the items were given.
    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    /// Width and height of the tracks and gaps together.
    pub fn extent(&self) -> Size {
        self.extent
    }

    /// `(column, row)` of the first cell of item `index`.
    pub fn cell(&self, index: usize) -> Option<(usize, usize)> {
        self.cells.get(index).map(|c| (c.col, c.row))
    }

    /// How many columns and rows there are, the implicit ones included.
    pub fn tracks(&self) -> (usize, usize) {
        (self.cols.len(), self.rows.len())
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

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn run(grid: Grid<'_>, rect: Rect, items: &[Item]) -> Layout {
        let mut layout = Layout::new();
        grid.layout(rect, items, &mut layout);
        layout
    }

    #[test]
    fn fr_tracks_split_what_px_and_auto_tracks_leave() {
        let cols = [
            Track::px(50.0),
            Track::auto(),
            Track::fr(1.0),
            Track::fr(3.0),
        ];
        let items = [Item::new().height(10.0), Item::sized(30.0, 10.0)];
        let l = run(
            Grid::new(&cols, &[Track::px(10.0)]).gap(10.0),
            Rect::new(0.0, 0.0, 300.0, 10.0),
            &items,
        );
        assert!(near(l.cols[1].size, 30.0), "auto follows its item");
        assert!(near(l.cols[2].size, 47.5), "(300 - 30 gaps - 80) / 4");
        assert!(near(l.cols[3].size, 142.5));
        assert!(near(l.cols[2].at, 50.0 + 10.0 + 30.0 + 10.0));
    }

    #[test]
    fn a_span_of_two_covers_both_tracks_and_the_gap() {
        let cols = [Track::px(60.0), Track::px(40.0), Track::px(20.0)];
        let items = [Item::new().span(2, 1).height(5.0)];
        let l = run(
            Grid::new(&cols, &[Track::px(5.0)]).gap(8.0),
            Rect::new(10.0, 20.0, 200.0, 5.0),
            &items,
        );
        let r = l.rects()[0];
        assert!(near(r.x, 10.0));
        assert!(near(r.width, 60.0 + 8.0 + 40.0));
    }

    #[test]
    fn auto_placement_skips_the_occupied_cells() {
        let cols = [Track::fr(1.0); 3];
        let items = [
            Item::new().at(1, 0),
            Item::new().span(2, 1).at(0, 1),
            Item::new(),
            Item::new(),
            Item::new(),
            Item::new(),
        ];
        let l = run(
            Grid::new(&cols, &[]),
            Rect::new(0.0, 0.0, 30.0, 40.0),
            &items,
        );
        let at: Vec<_> = (0..6).filter_map(|i| l.cell(i)).collect();
        assert_eq!(at, [(1, 0), (0, 1), (0, 0), (2, 0), (2, 1), (0, 2)]);
        assert_eq!(l.tracks(), (3, 3));
    }

    #[test]
    fn minmax_grows_to_its_max_and_fr_tracks_keep_their_min() {
        let cols = [Track::minmax(20.0, Limit::Px(50.0)), Track::fr(1.0)];
        let l = run(
            Grid::new(&cols, &[Track::fr(1.0)]),
            Rect::new(0.0, 0.0, 200.0, 10.0),
            &[Item::new()],
        );
        assert!(near(l.cols[0].size, 50.0));
        assert!(near(l.cols[1].size, 150.0));
        let tight = run(
            Grid::new(&cols, &[Track::fr(1.0)]),
            Rect::new(0.0, 0.0, 30.0, 10.0),
            &[Item::new()],
        );
        assert!(near(tight.cols[0].size, 30.0), "takes the room it can");
    }

    #[test]
    fn rtl_starts_at_the_right_and_a_fit_centres() {
        let cols = [Track::px(50.0), Track::px(50.0)];
        let items = [Item::sized(10.0, 10.0)
            .justify(Align::Center)
            .align(Align::End)];
        let l = run(
            Grid::new(&cols, &[Track::px(30.0)]).rtl(),
            Rect::new(0.0, 0.0, 100.0, 30.0),
            &items,
        );
        let r = l.rects()[0];
        assert!(near(r.x, 70.0) && near(r.y, 20.0));
    }
}
