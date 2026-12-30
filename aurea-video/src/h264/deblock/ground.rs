//! Rows of macroblocks that are smoothed apart from those above them.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use super::filter::{Limits, Line, filter};
use crate::common::sample::Sample;

/// Some rows of macroblocks in a plane.
pub(in crate::h264) struct Ground<'a, S> {
    pub(in crate::h264) samples: &'a mut [S],
    pub(in crate::h264) stride: usize,
    /// The first row of macroblocks.
    pub(in crate::h264) first: usize,
    /// The last rows of samples above it, which belong to others.
    pub(in crate::h264) above: Vec<S>,
}

impl<'a, S: Sample> Ground<'a, S> {
    /// Rows of samples above an edge that it looks at.
    pub(in crate::h264) const REACH: usize = 4;

    pub(in crate::h264) fn new(samples: &'a mut [S], stride: usize, first: usize) -> Self {
        let above = if first > 0 { Self::REACH * stride } else { 0 };
        Self {
            samples,
            stride,
            first,
            above: vec![S::default(); above],
        }
    }

    /// Whether the samples above a row of macroblocks are not in it.
    pub(super) const fn is_apart(&self, row: usize) -> bool {
        row == self.first && row > 0
    }

    /// Smooths the edge above the first row, from column `x` on.
    pub(super) fn filter_first(
        &mut self,
        x: usize,
        width: usize,
        strengths: [u8; 4],
        limits: Limits,
    ) {
        const WIDTH: usize = 16;
        let above = Self::REACH * WIDTH;
        let mut whole = [S::default(); 8 * WIDTH];
        let parts = whole.split_at_mut(above);
        for (part, from) in [(parts.0, &self.above[..]), (parts.1, &*self.samples)] {
            for (out, row) in part.chunks_mut(WIDTH).zip(from.chunks(self.stride)) {
                out[..width].copy_from_slice(&row[x..][..width]);
            }
        }
        let line = Line {
            at: above,
            across: WIDTH,
            along: 1,
        };
        filter(&mut whole, line, width / 4, strengths, limits);
        let parts = whole.split_at(above);
        for (part, to) in [
            (parts.0, &mut self.above[..]),
            (parts.1, &mut *self.samples),
        ] {
            for (row, from) in to.chunks_mut(self.stride).zip(part.chunks(WIDTH)) {
                row[x..][..width].copy_from_slice(&from[..width]);
            }
        }
    }

    /// The last `count` rows of samples in some columns.
    pub(in crate::h264) fn last(&self, count: usize, columns: Range<usize>) -> Vec<S> {
        let from = self.samples.len() - count * self.stride;
        let rows = self.samples[from..].chunks(self.stride);
        rows.flat_map(|row| &row[columns.clone()])
            .copied()
            .collect()
    }

    /// Takes [`last`](Self::last) of those above.
    pub(in crate::h264) fn take(&mut self, columns: Range<usize>, samples: &[S]) {
        let rows = self.above.chunks_mut(self.stride);
        for (row, from) in rows.zip(samples.chunks(columns.len().max(1))) {
            row[columns.clone()].copy_from_slice(from);
        }
    }
}
