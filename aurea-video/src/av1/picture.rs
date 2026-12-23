//! The samples of a picture while it is decoded.

use alloc::vec::Vec;

use crate::Error;

/// Rows of samples, whatever their depth.
#[derive(Clone, Debug, Default)]
pub(super) struct Plane {
    pub(super) samples: Vec<u16>,
    pub(super) stride: usize,
}

impl Plane {
    pub(super) fn new(stride: usize, rows: usize) -> Result<Self, Error> {
        Ok(Self {
            samples: filled(stride * rows, 0)?,
            stride,
        })
    }

    /// `len` samples to the right of one.
    #[inline(always)]
    pub(super) fn row(&self, x: usize, y: usize, len: usize) -> &[u16] {
        &self.samples[y * self.stride + x..][..len]
    }

    #[inline(always)]
    pub(super) fn row_mut(&mut self, x: usize, y: usize, len: usize) -> &mut [u16] {
        &mut self.samples[y * self.stride + x..][..len]
    }

    #[inline(always)]
    pub(super) fn at(&self, x: usize, y: usize) -> u16 {
        self.samples[y * self.stride + x]
    }
}

/// `len` times `value`, or [`Error::TooLarge`] when there is no memory for it.
pub(super) fn filled<T: Clone>(len: usize, value: T) -> Result<Vec<T>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    out.resize(len, value);
    Ok(out)
}
