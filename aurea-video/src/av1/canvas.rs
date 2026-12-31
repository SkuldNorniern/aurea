//! The samples of a plane in a row of superblocks, and the last ones above it.

use alloc::vec::Vec;

use crate::common::sample::Sample;

/// Places are those in the plane.
pub(super) struct Canvas<'a, S> {
    samples: &'a mut [S],
    stride: usize,
    /// Its first row.
    first: usize,
    /// The row before that one, as far as it was handed on.
    pub(super) above: Vec<S>,
}

impl<'a, S: Sample> Canvas<'a, S> {
    pub(super) fn new(samples: &'a mut [S], stride: usize, first: usize) -> Self {
        Self {
            samples,
            stride,
            first,
            above: Vec::new(),
        }
    }

    /// The last row, from `start` to `end` or the end of it.
    pub(super) fn last(&self, start: usize, end: usize) -> &[S] {
        let row = &self.samples[self.samples.len() - self.stride..];
        &row[start.min(self.stride)..end.min(self.stride)]
    }

    /// Takes a part of the row above.
    pub(super) fn put_above(&mut self, start: usize, samples: &[S]) {
        self.above.resize(start, S::default());
        self.above.extend_from_slice(samples);
    }

    #[inline(always)]
    pub(super) fn at(&self, x: usize, y: usize) -> S {
        self.row(x, y, 1)[0]
    }

    /// `len` samples to the right of one.
    #[inline(always)]
    pub(super) fn row(&self, x: usize, y: usize, len: usize) -> &[S] {
        match y.checked_sub(self.first) {
            Some(y) => &self.samples[y * self.stride + x..][..len],
            None => &self.above[x..][..len],
        }
    }

    #[inline(always)]
    pub(super) fn row_mut(&mut self, x: usize, y: usize, len: usize) -> &mut [S] {
        &mut self.samples[(y - self.first) * self.stride + x..][..len]
    }

    /// The rows from `y` on, each from `x` on.
    #[inline(always)]
    pub(super) fn below(&self, x: usize, y: usize) -> impl Iterator<Item = &[S]> {
        let rows = self.samples[(y - self.first) * self.stride..].chunks(self.stride);
        rows.map(move |row| &row[x..])
    }

    #[inline(always)]
    pub(super) fn below_mut(&mut self, x: usize, y: usize) -> impl Iterator<Item = &mut [S]> {
        let rows = self.samples[(y - self.first) * self.stride..].chunks_mut(self.stride);
        rows.map(move |row| &mut row[x..])
    }
}
