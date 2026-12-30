//! Values by place in a picture.

use alloc::vec::Vec;

use super::picture::filled;
use crate::Error;

/// Values for each unit of 4 samples, or larger ones, a row after the other.
#[derive(Debug, Default)]
pub(crate) struct Grid<T> {
    pub(crate) values: Vec<T>,
    pub(crate) columns: usize,
}

impl<T: Copy> Grid<T> {
    pub(crate) fn new((columns, rows): (usize, usize), value: T) -> Result<Self, Error> {
        Ok(Self {
            values: filled(columns * rows, value)?,
            columns,
        })
    }

    #[inline(always)]
    pub(crate) fn at(&self, column: usize, row: usize) -> &T {
        &self.values[row * self.columns + column]
    }

    #[inline(always)]
    pub(crate) fn at_mut(&mut self, column: usize, row: usize) -> &mut T {
        &mut self.values[row * self.columns + column]
    }

    pub(crate) fn rows(&self) -> usize {
        self.values.len().checked_div(self.columns).unwrap_or(0)
    }
}
