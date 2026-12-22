//! A list whose rows differ in height: [`RowHeights`] keeps what is known of them and
//! [`VariableList`] draws the rows in sight.

use std::fmt;
use std::iter::repeat_n;
use std::ops::Range;
use std::thread;
use std::time::Duration;

use super::{Layout, ListRow, Pick, Reveal, RowList, ScrollArea, ScrollStyle, scroll_into_view};
use crate::AureaResult;
use crate::render::Rect;
use crate::ui::frame::{Response, Ui};
use crate::ui::state::{Key, Sense, WidgetId};
use crate::ui::widget::scroll::Picks;
use crate::window::KeyCode;

/// Height changes smaller than this are not changes.
const SAME: f32 = 0.01;
/// Frames a reveal is re-applied while rows still turn out other than estimated.
const SETTLE: u8 = 4;

/// The row at the top of the view as of the last frame, and how far into it the view starts.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    index: usize,
    delta: f32,
    offset: f32,
}

/// A row height the sums can hold.
fn row_height(height: f32) -> f32 {
    if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    }
}

/// The heights of the rows of a [`VariableList`], which the app keeps across frames.
///
/// Rows not yet drawn count as the estimate. Prefix sums sit in a Fenwick tree, so placing a row
/// or finding the row at a height costs O(log n) however long the list is.
#[derive(Clone, Debug)]
pub struct RowHeights {
    heights: Vec<f32>,
    measured: Vec<bool>,
    /// Fenwick tree over `heights`, one-based.
    tree: Vec<f64>,
    estimate: f32,
    anchor: Option<Anchor>,
    reveal: Option<usize>,
    tries: u8,
}

impl RowHeights {
    /// Heights for `count` rows, each `estimate` tall until measured. A row is at least one
    /// pixel; an infinite estimate counts as one.
    pub fn new(count: usize, estimate: f32) -> Self {
        let estimate = row_height(estimate);
        let mut heights = Self {
            heights: vec![estimate; count],
            measured: vec![false; count],
            tree: Vec::new(),
            estimate,
            anchor: None,
            reveal: None,
            tries: 0,
        };
        heights.rebuild();
        heights
    }

    fn rebuild(&mut self) {
        let n = self.heights.len();
        self.tree.clear();
        self.tree.push(0.0);
        self.tree.extend(self.heights.iter().map(|h| f64::from(*h)));
        for i in 1..=n {
            let up = i + (i & i.wrapping_neg());
            if up <= n {
                let below = self.tree[i];
                self.tree[up] += below;
            }
        }
    }

    fn add(&mut self, row: usize, by: f64) {
        let n = self.heights.len();
        let mut i = row + 1;
        while i <= n {
            self.tree[i] += by;
            i += i & i.wrapping_neg();
        }
    }

    /// Height of the first `rows` rows.
    fn prefix(&self, rows: usize) -> f64 {
        let mut i = rows.min(self.heights.len());
        let mut sum = 0.0;
        while i > 0 {
            sum += self.tree[i];
            i &= i - 1;
        }
        sum
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.heights.len()
    }

    /// Whether there are no rows.
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    /// Height a row counts as until it is measured.
    pub fn estimate(&self) -> f32 {
        self.estimate
    }

    /// Changes the estimate; rows already measured keep their height.
    pub fn set_estimate(&mut self, estimate: f32) {
        self.estimate = row_height(estimate);
        for (h, seen) in self.heights.iter_mut().zip(&self.measured) {
            if !seen {
                *h = self.estimate;
            }
        }
        self.rebuild();
    }

    /// Height of `index`, measured or estimated.
    pub fn height(&self, index: usize) -> f32 {
        self.heights.get(index).copied().unwrap_or(self.estimate)
    }

    /// Whether `index` has been measured.
    pub fn is_measured(&self, index: usize) -> bool {
        self.measured.get(index).copied().unwrap_or(false)
    }

    /// Records the measured `height` of `index`; true if it differs from what was counted.
    pub fn set(&mut self, index: usize, height: f32) -> bool {
        let Some(old) = self.heights.get(index).copied() else {
            return false;
        };
        let height = if height.is_finite() {
            height.max(1.0)
        } else {
            old
        };
        self.measured[index] = true;
        if (height - old).abs() < SAME {
            return false;
        }
        self.heights[index] = height;
        self.add(index, f64::from(height) - f64::from(old));
        true
    }

    /// Makes room for `n` unmeasured rows at `at`. The row at the top of the view stays where it is
    /// on screen when they go above it.
    pub fn insert(&mut self, at: usize, n: usize) {
        let at = at.min(self.heights.len());
        self.heights.splice(at..at, repeat_n(self.estimate, n));
        self.measured.splice(at..at, repeat_n(false, n));
        self.rebuild();
        if let Some(a) = &mut self.anchor
            && a.index >= at
        {
            a.index += n;
        }
        if let Some(r) = &mut self.reveal
            && *r >= at
        {
            *r += n;
        }
    }

    /// Takes out the rows in `range`. The row at the top of the view stays where it is on screen
    /// when they go above it.
    pub fn remove(&mut self, range: Range<usize>) {
        let end = range.end.min(self.heights.len());
        let start = range.start.min(end);
        let n = end - start;
        if n == 0 {
            return;
        }
        self.heights.drain(start..end);
        self.measured.drain(start..end);
        self.rebuild();
        if let Some(a) = &mut self.anchor {
            if a.index >= end {
                a.index -= n;
            } else if a.index >= start {
                a.index = start;
                a.delta = 0.0;
            }
        }
        match self.reveal {
            Some(r) if r >= end => self.reveal = Some(r - n),
            Some(r) if r >= start => self.reveal = None,
            _ => {}
        }
    }

    /// `count` unmeasured rows, as for a new list.
    pub fn reset(&mut self, count: usize) {
        self.heights.clear();
        self.heights.resize(count, self.estimate);
        self.measured.clear();
        self.measured.resize(count, false);
        self.rebuild();
        self.anchor = None;
        self.reveal = None;
    }

    /// Height of all rows.
    #[allow(clippy::cast_possible_truncation)]
    pub fn total(&self) -> f32 {
        self.prefix(self.heights.len()) as f32
    }

    /// Where `index` starts; the total for the row past the last.
    #[allow(clippy::cast_possible_truncation)]
    pub fn offset_of(&self, index: usize) -> f32 {
        self.prefix(index) as f32
    }

    /// The row that covers `y`, the first for `y` above the list and the last for `y` below it.
    pub fn index_at(&self, y: f32) -> usize {
        let n = self.heights.len();
        if n == 0 || y.is_nan() {
            return 0;
        }
        let mut y = f64::from(y);
        let mut at = 0;
        let mut step = 1usize << n.ilog2();
        while step > 0 {
            let next = at + step;
            if next <= n && self.tree[next] <= y {
                at = next;
                y -= self.tree[next];
            }
            step >>= 1;
        }
        at.min(n - 1)
    }

    /// Asks the list to scroll `index` fully into view, by the nearest edge, the next time it is
    /// shown. It holds for a few frames while the rows round it are measured.
    pub fn reveal(&mut self, index: usize) {
        self.reveal = Some(index);
        self.tries = 0;
    }

    /// The offset that keeps the anchored row where it was, if the rows above it changed and
    /// `offset` is still where the last frame left it.
    fn anchored(&mut self, offset: f32) -> Option<f32> {
        let a = self.anchor.take()?;
        if offset <= 0.0 || (offset - a.offset).abs() > 0.5 || a.index >= self.heights.len() {
            return None;
        }
        let target = self.offset_of(a.index) + a.delta;
        ((target - offset).abs() > SAME).then_some(target)
    }

    /// The anchor of the last frame, if `offset` is still where that frame left it.
    fn held_anchor(&self, offset: f32) -> Option<Anchor> {
        self.anchor.filter(|a| {
            offset > 0.0 && (offset - a.offset).abs() <= 0.5 && a.index < self.heights.len()
        })
    }

    /// How far to shift `offset` so the anchored row `a` keeps its place under the scroll `moved`
    /// since the frame began, now the rows above it are measured; and the anchor to keep. Scrolling
    /// up the row that was in view stays the anchor, up to one `view` away.
    fn follow(&self, a: Anchor, (offset, moved): (f32, f32), view: f32) -> (f32, Option<Anchor>) {
        if moved.abs() > view {
            return (0.0, None);
        }
        let delta = a.delta + moved;
        let by = self.offset_of(a.index) + delta - offset;
        let keep = (moved < 0.0 && delta >= -view).then_some(Anchor {
            index: a.index,
            delta,
            offset: offset + by,
        });
        (by, keep)
    }

    /// The keys' view of the list: a page is the rows from the cursor that fit `view`.
    #[allow(clippy::cast_precision_loss)]
    fn key_layout(&self, cursor: Option<usize>, view: f32) -> Layout {
        let count = self.heights.len();
        let at = cursor.unwrap_or(0).min(count.saturating_sub(1));
        let fits = self
            .index_at(self.offset_of(at) + view)
            .saturating_sub(at)
            .max(1);
        Layout {
            count,
            columns: 1,
            page: fits as f32,
        }
    }

    /// Ends a pending reveal once its row is drawn as counted, or after a few tries; false while
    /// it holds.
    fn settle(&mut self, stable: bool) -> bool {
        self.tries += 1;
        let done = stable || self.tries >= SETTLE;
        if done {
            self.reveal = None;
        }
        done
    }

    fn anchor_at(&mut self, offset: f32) {
        self.anchor = (offset > 0.0 && !self.heights.is_empty()).then(|| {
            let index = self.index_at(offset);
            Anchor {
                index,
                delta: offset - self.offset_of(index),
                offset,
            }
        });
    }
}

/// Shifts `offset` so the row the last frame anchored on keeps its place, now the rows above it
/// are measured, and anchors the next frame. `started` is the offset the frame began with; whether
/// another frame is needed.
fn keep_place<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    heights: &mut RowHeights,
    held: Option<Anchor>,
    (offset, started): (&mut f32, f32),
    view: f32,
) -> bool {
    let mut shifted = false;
    let mut carried = None;
    if let Some(a) = held {
        let (by, keep) = heights.follow(a, (*offset, *offset - started), view);
        if by.abs() > SAME {
            ScrollArea::shift(ui, id, offset, by);
            shifted = true;
        }
        carried = keep;
    }
    match carried {
        Some(a) => heights.anchor = Some(a),
        None => heights.anchor_at(*offset),
    }
    shifted
}

#[derive(Default)]
struct Steered {
    changed: bool,
    activated: bool,
}

/// Follows the keys over the rows; a pick that moved is asked to be revealed.
fn steer<Id: WidgetId>(
    ui: &Ui<'_, Id>,
    heights: &mut RowHeights,
    selected: &mut Pick<'_>,
    view: f32,
) -> Steered {
    if matches!(selected, Pick::None) || heights.is_empty() {
        return Steered::default();
    }
    let layout = heights.key_layout(selected.cursor(), view);
    let changed = selected.keys(ui, layout);
    let cursor = selected.cursor();
    if changed && let Some(at) = cursor {
        heights.reveal(at);
    }
    Steered {
        changed,
        activated: cursor.is_some() && ui.keys().any(|(k, _)| k == KeyCode::Enter),
    }
}

/// A long list of rows of differing heights, only those in sight drawn. [`RowHeights`] keeps the
/// height each row is given with [`VariableRows::set_height`].
///
/// ```rust,no_run
/// # use aurea::ui::{RowHeights, Ui, VariableList};
/// # fn f(ui: &mut Ui<'_>, offset: &mut f32, heights: &mut RowHeights) -> aurea::AureaResult<()> {
/// let view = aurea::Rect::new(0.0, 0.0, 200.0, 300.0);
/// let mut rows = VariableList::new(offset, heights).begin(ui, 1, view)?;
/// while let Some((ui, row)) = rows.next_row() {
///     ui.fill(row.rect.inset(2.0), ui.theme.palette.raised)?;
///     rows.set_height(if row.index % 3 == 0 { 48.0 } else { 24.0 });
/// }
/// rows.end()?;
/// # Ok(())
/// # }
/// ```
#[must_use = "a widget does nothing until it is shown"]
pub struct VariableList<'v> {
    offset: &'v mut f32,
    heights: &'v mut RowHeights,
    selected: Pick<'v>,
    style: Option<ScrollStyle>,
    reveal: Reveal,
}

impl<'v> VariableList<'v> {
    /// Creates a list of the rows `heights` knows, scrolled to `offset`.
    pub fn new(offset: &'v mut f32, heights: &'v mut RowHeights) -> Self {
        Self {
            offset,
            heights,
            selected: Pick::None,
            style: None,
            reveal: Reveal::default(),
        }
    }

    /// How long the bar stays after the content stops moving; 0.9 seconds by default.
    pub fn linger(mut self, linger: Duration) -> Self {
        self.reveal.linger = linger;
        self
    }

    /// Shows the bar whenever the content is taller than the area, not only while it moves.
    pub fn always_show_bar(mut self, always: bool) -> Self {
        self.reveal.always = always;
        self
    }

    /// Sets the variable that holds the pick.
    pub fn selected(mut self, selected: &'v mut Option<usize>) -> Self {
        self.selected = Pick::One(selected);
        self
    }

    /// Picks several rows into `picks`, as [`super::ListView::multi_select`].
    pub fn multi_select(mut self, picks: &'v mut Picks) -> Self {
        self.selected = Pick::Many(picks);
        self
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: ScrollStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// [`Self::begin`] with `row` drawing each row and returning the height it came to.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        mut row: impl FnMut(&mut Ui<'_, Id>, ListRow) -> AureaResult<f32>,
    ) -> AureaResult<Response> {
        let mut rows = self.begin(ui, id, rect)?;
        while let Some((ui, at)) = rows.next_row() {
            let height = row(ui, at)?;
            rows.set_height(height);
        }
        rows.end()
    }

    /// Begins the list; [`VariableRows::next_row`] hands out the rows in sight to draw.
    pub fn begin<'u, 'a, Id: WidgetId>(
        self,
        ui: &'u mut Ui<'a, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<VariableRows<'u, 'a, 'v, Id>> {
        let Self {
            offset,
            heights,
            mut selected,
            style,
            reveal,
        } = self;
        let count = heights.len();
        selected.keep_below(count);
        let held = heights.held_anchor(*offset);
        if let Some(target) = heights.anchored(*offset) {
            ScrollArea::shift(ui, id, offset, target - *offset);
        }
        let started = *offset;
        let input = ui.interact(id, 1, rect, Sense::Adjust, !matches!(selected, Pick::None));
        let keyed = if input.focused {
            steer(ui, heights, &mut selected, rect.height)
        } else {
            Steered::default()
        };
        let wanted = heights.reveal.filter(|r| *r < count);
        if let Some(at) = wanted {
            let top = heights.offset_of(at);
            scroll_into_view(offset, top, top + heights.height(at), rect.height);
        }
        let mut area = ScrollArea::new(&mut *offset, heights.total());
        area.reveal = reveal;
        if let Some(style) = style {
            area = area.style(style);
        }
        let ring = ui.eased(id, 1, input).focus;
        let press = ui.press(id, 0);
        let pointer = ui
            .pointer()
            .filter(|at| ui.state.hovers(Key::new(id, 0), *at));
        let area = area.begin(ui, id, rect)?;
        let first = heights.index_at((rect.y - area.content.y).max(0.0));
        let y = area.content.y + heights.offset_of(first);
        let mut list = RowList::new(area, selected, press, pointer, ring, input);
        (list.changed, list.activated) = (keyed.changed, keyed.activated);
        Ok(VariableRows {
            list,
            heights,
            id,
            held,
            started,
            next: first,
            y,
            drawing: None,
            wanted,
            wanted_drawn: false,
            wanted_moved: false,
            measured: false,
        })
    }
}

/// A [`VariableList`] being drawn, from [`VariableList::begin`].
///
/// ```rust,no_run
/// # use aurea::ui::{RowHeights, Ui, VariableList};
/// # fn f(ui: &mut Ui<'_>, offset: &mut f32, heights: &mut RowHeights) -> aurea::AureaResult<()> {
/// let view = aurea::Rect::new(0.0, 0.0, 200.0, 300.0);
/// let mut rows = VariableList::new(offset, heights).begin(ui, 1, view)?;
/// while let Some((ui, row)) = rows.next_row() {
///     ui.fill(row.rect.inset(2.0), ui.theme.palette.raised)?;
///     rows.set_height(if row.index % 3 == 0 { 48.0 } else { 24.0 });
/// }
/// rows.end()?;
/// # Ok(())
/// # }
/// ```
///
/// A row drawn without [`Self::set_height`] keeps the height it was counted as, so
/// [`ListRow::rect`] is right for it next frame too. Dropping the guard, as an early `?` does, ends
/// the list as [`Self::end`] does and only loses the [`Response`].
#[must_use = "the list ends as soon as this is dropped"]
pub struct VariableRows<'u, 'a, 'v, Id: WidgetId = u32> {
    list: RowList<'u, 'a, 'v, Id>,
    heights: &'v mut RowHeights,
    id: Id,
    held: Option<Anchor>,
    started: f32,
    next: usize,
    /// Where the next row starts.
    y: f32,
    /// The row handed out and not yet placed.
    drawing: Option<(ListRow, Option<f32>)>,
    wanted: Option<usize>,
    wanted_drawn: bool,
    wanted_moved: bool,
    measured: bool,
}

impl<'a, Id: WidgetId> VariableRows<'_, 'a, '_, Id> {
    /// The next row in sight, and the [`Ui`] to draw it with; `None` after the last.
    pub fn next_row(&mut self) -> Option<(&mut Ui<'a, Id>, ListRow)> {
        self.place();
        let area = &self.list.area;
        if self.next >= self.heights.len() || self.y >= area.rect.bottom() {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let at = Rect::new(
            area.content.x,
            self.y,
            area.content.width,
            self.heights.height(index),
        );
        let row = self.list.row(index, at);
        self.drawing = Some((row, None));
        Some((self.list.area.ui, row))
    }

    /// The height the row just handed out came to. The next row starts under it. One that is not
    /// positive is ignored, as is a call with no row out.
    pub fn set_height(&mut self, height: f32) {
        if let Some((_, got)) = &mut self.drawing {
            *got = Some(height);
        }
    }

    /// Takes in the row handed out: its height, and where it landed.
    fn place(&mut self) {
        let Some((row, got)) = self.drawing.take() else {
            return;
        };
        let i = row.index;
        let moved = got.is_some_and(|got| got > 0.0 && self.heights.set(i, got));
        self.measured |= moved;
        let at = Rect::new(
            row.rect.x,
            row.rect.y,
            row.rect.width,
            self.heights.height(i),
        );
        self.list.drawn(i, at, row.hovered);
        if self.wanted == Some(i) {
            self.wanted_drawn = true;
            self.wanted_moved = moved;
        }
        self.y += at.height;
    }

    /// Ends the list. A click on a row is taken for the rows handed out so far.
    pub fn end(mut self) -> AureaResult<Response> {
        self.finish()
    }

    fn finish(&mut self) -> AureaResult<Response> {
        self.place();
        let response = self.list.area.finish()?;
        let area = &mut self.list.area;
        let height = area.rect.height;
        // Rows measured above the one in view move it; the offset follows, by the scroll only.
        self.measured |= keep_place(
            area.ui,
            self.id,
            self.heights,
            self.held,
            (area.offset, self.started),
            height,
        );
        let unsettled =
            self.wanted.is_some() && !self.heights.settle(self.wanted_drawn && !self.wanted_moved);
        // The scroll room came from the heights before this frame; another frame uses the new ones.
        if self.measured || unsettled {
            area.ui.mark_changed();
        }
        self.list.pick(response)
    }
}

impl<Id: WidgetId> fmt::Debug for VariableRows<'_, '_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VariableRows").finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Drop for VariableRows<'_, '_, '_, Id> {
    fn drop(&mut self) {
        // the area lifts its own clip in a panic
        if self.list.is_open()
            && !thread::panicking()
            && let Err(e) = self.finish()
        {
            log::warn!("list: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;

    /// Heights from a fixed pseudo-random walk, 12 to 91.
    fn spread(n: usize) -> Vec<f32> {
        let mut x = 12345u32;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                12.0 + ((x >> 16) % 80) as f32
            })
            .collect()
    }

    fn filled(data: &[f32]) -> RowHeights {
        let mut heights = RowHeights::new(data.len(), 30.0);
        for (i, h) in data.iter().enumerate() {
            heights.set(i, *h);
        }
        heights
    }

    #[allow(clippy::cast_possible_truncation)]
    #[test]
    fn prefix_sums_and_lookups_match_a_plain_sum() {
        let data = spread(1000);
        let heights = filled(&data);
        let mut sum = 0.0f64;
        for (i, h) in data.iter().enumerate() {
            assert!(
                (f64::from(heights.offset_of(i)) - sum).abs() < 0.01,
                "row {i}"
            );
            assert_eq!(heights.index_at((sum + f64::from(*h) / 2.0) as f32), i);
            sum += f64::from(*h);
        }
        assert!((f64::from(heights.total()) - sum).abs() < 0.01);
        assert_eq!(heights.index_at(-5.0), 0);
        assert_eq!(heights.index_at(1e9), data.len() - 1);
    }

    #[test]
    fn rows_inserted_or_removed_keep_the_sums_right() {
        let mut data = spread(200);
        let mut heights = filled(&data);
        heights.insert(10, 3);
        data.splice(10..10, [30.0; 3]);
        heights.remove(50..70);
        data.drain(50..70);
        assert_eq!(heights.len(), data.len());
        let total: f32 = data.iter().sum();
        assert!((heights.total() - total).abs() < 0.01);
        let before: f32 = data[..120].iter().sum();
        assert!((heights.offset_of(120) - before).abs() < 0.01);
    }

    /// One frame at a time of a list 200 by 100 whose items are `data` tall.
    struct Scene {
        rig: Rig,
        offset: f32,
        heights: RowHeights,
        data: Vec<f32>,
        picked: Option<usize>,
        rows: Vec<(usize, Rect)>,
    }

    impl Scene {
        fn new(count: usize) -> Self {
            let data = spread(count);
            let mut scene = Self {
                rig: Rig::new(200, 100).still(),
                offset: 0.0,
                heights: RowHeights::new(count, 30.0),
                data,
                picked: None,
                rows: Vec::new(),
            };
            scene.frames(3);
            scene
        }

        fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame();
            }
        }

        fn frame(&mut self) {
            self.rows.clear();
            let (data, rows) = (&self.data, &mut self.rows);
            self.rig.frame(|ui| {
                let style = ScrollStyle {
                    smooth: false,
                    ..ScrollStyle::new(ui.theme)
                };
                VariableList::new(&mut self.offset, &mut self.heights)
                    .selected(&mut self.picked)
                    .style(style)
                    .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 100.0), |_, row| {
                        rows.push((row.index, row.rect));
                        Ok(data[row.index])
                    })
                    .expect("list");
            });
        }

        /// The first row that meets the view, and where it starts on screen.
        fn top(&self) -> (usize, f32) {
            let (i, r) = self
                .rows
                .iter()
                .find(|(_, r)| r.bottom() > 0.0)
                .expect("rows");
            (*i, r.y)
        }
    }

    #[test]
    fn a_notch_up_into_taller_rows_moves_the_view_by_the_notch() {
        let mut s = Scene::new(100);
        s.data = vec![80.0; 100];
        s.offset = 1500.0;
        s.frames(4);
        let (index, before) = s.top();
        s.rig.wheel(100.0, 50.0, 0.0, 1.0);
        s.frames(4);
        let after = s.rows.iter().find(|(i, _)| *i == index).map(|(_, r)| r.y);
        let step = after.expect("still in view") - before;
        assert!(step > 0.0 && step < 80.0, "moved by {step}");
    }

    #[test]
    fn measuring_shorter_rows_than_estimated_asks_for_frames_until_it_fills_the_view() {
        let mut s = Scene::new(0);
        s.data = vec![12.0; 100];
        s.heights = RowHeights::new(100, 30.0);
        s.offset = s.heights.total() - 100.0;
        let mut asked = 0;
        while asked < 30 {
            s.frame();
            if !s.rig.state.wants_frame() {
                break;
            }
            asked += 1;
        }
        assert!(asked < 30, "settles");
        let last = s.rows.last().expect("rows").1;
        assert!((last.bottom() - 100.0).abs() < 0.5, "{}", last.bottom());
    }

    #[test]
    fn rows_above_the_top_row_change_without_moving_it() {
        let mut s = Scene::new(500);
        s.offset = 2_000.5;
        s.frames(3);
        let (index, y) = s.top();
        s.heights.insert(3, 7);
        s.data.splice(3..3, [55.0; 7]);
        s.frames(3);
        assert_eq!(s.top().0, index + 7, "inserted above");
        assert!((s.top().1 - y).abs() < 0.01);
        s.heights.remove(0..5);
        s.data.drain(0..5);
        s.frames(3);
        assert_eq!(s.top().0, index + 2, "removed above");
        assert!((s.top().1 - y).abs() < 0.01);
        s.data[1] += 40.0;
        s.heights.set(1, s.data[1]);
        s.frames(3);
        assert!((s.top().1 - y).abs() < 0.01, "remeasured above");
    }

    #[test]
    fn a_reveal_brings_the_row_fully_into_view() {
        let mut s = Scene::new(500);
        s.heights.reveal(300);
        s.frames(6);
        let (_, at) = *s.rows.iter().find(|(i, _)| *i == 300).expect("drawn");
        assert!(at.y >= -0.01 && at.bottom() <= 100.01, "{at:?}");
        assert!((at.bottom() - 100.0).abs() < 0.01, "entered from below");
        s.heights.reveal(100);
        s.frames(6);
        let (_, at) = *s.rows.iter().find(|(i, _)| *i == 100).expect("drawn");
        assert!(at.y.abs() < 0.01, "entered from above: {at:?}");
    }

    #[test]
    fn down_past_the_bottom_reveals_the_next_row() {
        let mut s = Scene::new(200);
        s.rig.key(KeyCode::Tab);
        s.frame();
        let last = s
            .rows
            .iter()
            .rev()
            .find(|(_, r)| r.bottom() <= 100.0)
            .expect("rows")
            .0;
        s.picked = Some(last);
        s.frame();
        s.rig.key(KeyCode::Down);
        s.frames(4);
        assert_eq!(s.picked, Some(last + 1));
        let (_, at) = *s.rows.iter().find(|(i, _)| *i == last + 1).expect("drawn");
        assert!(at.y >= -0.01 && at.bottom() <= 100.01, "{at:?}");
    }

    #[test]
    fn page_down_moves_about_a_view() {
        let mut s = Scene::new(200);
        s.picked = Some(0);
        s.rig.key(KeyCode::Tab);
        s.frame();
        s.rig.key(KeyCode::PageDown);
        s.frames(4);
        let at = s.picked.expect("picked");
        assert!(at > 0);
        let (top, next) = (s.heights.offset_of(at), s.heights.offset_of(at + 1));
        assert!(top <= 100.0 && next > 100.0, "{top} to {next}");
    }
}
