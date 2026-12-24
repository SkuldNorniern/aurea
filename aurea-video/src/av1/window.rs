//! Parts of a frame that tiles change at the same time.

use alloc::vec::Vec;

use super::header::Tiles;

/// A part of rows that belong together. Places are those in the whole.
#[derive(Debug)]
pub(super) struct Window<'a, T> {
    rows: Vec<&'a mut [T]>,
    /// The first column and row.
    first: (usize, usize),
}

impl<'a, T> Window<'a, T> {
    /// The part of each tile in `values`, a row of `stride` after the other. A value is for as many
    /// samples as a power of two tells, both ways. The last tiles have all that is over.
    pub(super) fn split(
        values: &'a mut [T],
        stride: usize,
        tiles: &Tiles,
        shifts: (u8, u8),
    ) -> Vec<Self> {
        let columns = tiles.columns.places(shifts.0, stride);
        let height = values.len().checked_div(stride).unwrap_or(0);
        let rows = tiles.rows.places(shifts.1, height);
        let across = tiles.columns.count();
        let mut windows = Vec::with_capacity(tiles.count());
        for row in rows.windows(2) {
            windows.extend(columns[..across].iter().map(|&column| Window {
                rows: Vec::with_capacity(row[1] - row[0]),
                first: (column, row[0]),
            }));
        }
        let mut lines = values.chunks_mut(stride.max(1));
        for (row, windows) in rows.windows(2).zip(windows.chunks_mut(across)) {
            for mut line in lines.by_ref().take(row[1] - row[0]) {
                for (window, column) in windows.iter_mut().zip(columns.windows(2)) {
                    let (part, rest) = line.split_at_mut(column[1] - column[0]);
                    window.rows.push(part);
                    line = rest;
                }
            }
        }
        windows
    }

    #[inline(always)]
    pub(super) fn at(&self, x: usize, y: usize) -> &T {
        &self.rows[y - self.first.1][x - self.first.0]
    }

    /// `len` values to the right of one.
    #[inline(always)]
    pub(super) fn row(&self, x: usize, y: usize, len: usize) -> &[T] {
        &self.rows[y - self.first.1][x - self.first.0..][..len]
    }

    #[inline(always)]
    pub(super) fn row_mut(&mut self, x: usize, y: usize, len: usize) -> &mut [T] {
        &mut self.rows[y - self.first.1][x - self.first.0..][..len]
    }

    /// The rows from `y` on, each from `x` on.
    #[inline(always)]
    pub(super) fn below(&self, x: usize, y: usize) -> impl Iterator<Item = &[T]> {
        let x = x - self.first.0;
        self.rows[y - self.first.1..]
            .iter()
            .map(move |row| &row[x..])
    }

    #[inline(always)]
    pub(super) fn below_mut(&mut self, x: usize, y: usize) -> impl Iterator<Item = &mut [T]> {
        let x = x - self.first.0;
        let rows = self.rows[y - self.first.1..].iter_mut();
        rows.map(move |row| &mut row[x..])
    }
}

impl<T: Copy> Window<'_, T> {
    /// Puts `value` on a part, as far as it is in the window.
    #[inline(always)]
    pub(super) fn fill(
        &mut self,
        (x, y): (usize, usize),
        (width, height): (usize, usize),
        value: T,
    ) {
        for row in self.below_mut(x, y).take(height) {
            let end = width.min(row.len());
            row[..end].fill(value);
        }
    }
}
