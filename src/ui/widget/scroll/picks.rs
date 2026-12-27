//! The rows picked in a [`ListView`](super::ListView) that picks several.

use std::ops::Range;

/// Picked rows, kept as sorted ranges, and the row the keys move from.
///
/// ```
/// use aurea::ui::Picks;
///
/// let mut picks = Picks::new();
/// picks.pick(2);
/// picks.extend_to(5);
/// picks.toggle(3);
/// assert_eq!(picks.iter().collect::<Vec<_>>(), [2, 4, 5]);
/// assert_eq!(picks.cursor(), Some(3));
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picks {
    ranges: Vec<Range<usize>>,
    cursor: Option<usize>,
    anchor: Option<usize>,
}

impl Picks {
    /// Nothing picked.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether row `index` is picked.
    pub fn contains(&self, index: usize) -> bool {
        let after = self.ranges.partition_point(|r| r.start <= index);
        after > 0 && self.ranges[after - 1].end > index
    }

    /// How many rows are picked.
    pub fn len(&self) -> usize {
        self.ranges.iter().map(ExactSizeIterator::len).sum()
    }

    /// Whether no row is picked.
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// The picked rows in order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.ranges.iter().flat_map(Clone::clone)
    }

    /// The picked rows as sorted ranges that do not touch.
    pub fn ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }

    /// The row last picked or moved to.
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// Picks no row.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Picks `index` alone, as a plain click does.
    pub fn pick(&mut self, index: usize) {
        self.ranges.clear();
        self.ranges.push(index..index + 1);
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Moves the cursor to `index` and leaves what is picked, as an arrow key with ctrl does.
    pub fn move_to(&mut self, index: usize) {
        self.cursor = Some(index);
    }

    /// Adds `index` or takes it out, as a click with ctrl or command does.
    pub fn toggle(&mut self, index: usize) {
        if self.contains(index) {
            self.remove(index..index + 1);
        } else {
            self.add(index..index + 1);
        }
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Picks the rows from the last plain or toggled pick to `index`, as a click with shift does.
    /// Before any pick they start at the cursor.
    pub fn extend_to(&mut self, index: usize) {
        let anchor = self.anchor.or(self.cursor).unwrap_or(index);
        self.ranges.clear();
        self.ranges.push(anchor.min(index)..anchor.max(index) + 1);
        self.cursor = Some(index);
        self.anchor = Some(anchor);
    }

    /// Picks every row of a list of `count`.
    pub fn pick_all(&mut self, count: usize) {
        self.ranges.clear();
        if count > 0 {
            self.ranges.push(0..count);
        }
    }

    /// Drops rows at or past `count`, for a list that shrank.
    pub fn keep_below(&mut self, count: usize) {
        self.remove(count..usize::MAX);
        let last = count.checked_sub(1);
        self.cursor = self
            .cursor
            .map(|at| at.min(last.unwrap_or(0)))
            .filter(|_| count > 0);
        self.anchor = self
            .anchor
            .map(|at| at.min(last.unwrap_or(0)))
            .filter(|_| count > 0);
    }

    fn add(&mut self, range: Range<usize>) {
        let first = self.ranges.partition_point(|r| r.end < range.start);
        let past = self.ranges.partition_point(|r| r.start <= range.end);
        let merged = self.ranges[first..past]
            .iter()
            .fold(range, |all, r| all.start.min(r.start)..all.end.max(r.end));
        self.ranges.splice(first..past, [merged]);
    }

    fn remove(&mut self, cut: Range<usize>) {
        let first = self.ranges.partition_point(|r| r.end <= cut.start);
        let past = self.ranges.partition_point(|r| r.start < cut.end);
        let kept: Vec<Range<usize>> = self.ranges[first..past]
            .iter()
            .flat_map(|r| [r.start..cut.start.max(r.start), cut.end.min(r.end)..r.end])
            .filter(|r| !r.is_empty())
            .collect();
        self.ranges.splice(first..past, kept);
    }
}
