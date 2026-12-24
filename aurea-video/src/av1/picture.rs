//! The samples of a picture while it is decoded.

use alloc::vec;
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
            samples: zeroed(stride * rows)?,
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

    pub(super) fn whole(&mut self) -> Rows<'_> {
        Rows {
            samples: &mut self.samples,
            stride: self.stride,
            first: 0,
        }
    }

    /// The rows up to `first`, then `height` at a time.
    pub(super) fn cut(&mut self, first: usize, height: usize) -> Vec<Rows<'_>> {
        let stride = self.stride;
        let end = (first * stride).min(self.samples.len());
        let (samples, rest) = self.samples.split_at_mut(end);
        let mut all = Vec::new();
        all.push(Rows {
            samples,
            stride,
            first: 0,
        });
        let rest = rest.chunks_mut(height * stride).enumerate();
        all.extend(rest.map(|(at, samples)| Rows {
            samples,
            stride,
            first: first + at * height,
        }));
        all
    }
}

/// Rows of a plane that one thread changes. Places are those in the plane.
pub(super) struct Rows<'a> {
    pub(super) samples: &'a mut [u16],
    pub(super) stride: usize,
    pub(super) first: usize,
}

impl Rows<'_> {
    #[inline(always)]
    pub(super) fn row_mut(&mut self, x: usize, y: usize, len: usize) -> &mut [u16] {
        &mut self.samples[(y - self.first) * self.stride + x..][..len]
    }
}

/// `len` times `value`, or [`Error::TooLarge`] when there is no memory for it.
pub(super) fn filled<T: Clone>(len: usize, value: T) -> Result<Vec<T>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    out.resize(len, value);
    Ok(out)
}

/// [`filled`] with zeros that cost nothing until they are used, as systems give memory that way.
pub(super) fn zeroed<T: Clone + Default>(len: usize) -> Result<Vec<T>, Error> {
    // `vec!` has no way to tell that there is not enough
    let mut probe = Vec::<T>::new();
    probe.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    drop(probe);
    Ok(vec![T::default(); len])
}
