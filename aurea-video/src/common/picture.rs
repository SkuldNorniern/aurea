//! The samples of a picture while it is decoded.

use alloc::vec;
use alloc::vec::Vec;

use crate::Error;

/// Rows of samples, whatever their depth.
#[derive(Clone, Debug, Default)]
pub(crate) struct Plane<S> {
    pub(crate) samples: Vec<S>,
    pub(crate) stride: usize,
}

impl<S: Copy + Default> Plane<S> {
    pub(crate) fn new(stride: usize, rows: usize) -> Result<Self, Error> {
        Ok(Self {
            samples: zeroed(stride * rows)?,
            stride,
        })
    }

    /// `len` samples to the right of one.
    #[inline(always)]
    pub(crate) fn row(&self, x: usize, y: usize, len: usize) -> &[S] {
        &self.samples[y * self.stride + x..][..len]
    }

    #[inline(always)]
    pub(crate) fn row_mut(&mut self, x: usize, y: usize, len: usize) -> &mut [S] {
        &mut self.samples[y * self.stride + x..][..len]
    }

    pub(crate) fn whole(&mut self) -> Rows<'_, S> {
        Rows {
            samples: &mut self.samples,
            stride: self.stride,
            first: 0,
        }
    }

    /// The rows up to `first`, then `height` at a time.
    pub(crate) fn cut(&mut self, first: usize, height: usize) -> Vec<Rows<'_, S>> {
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
pub(crate) struct Rows<'a, S> {
    pub(crate) samples: &'a mut [S],
    pub(crate) stride: usize,
    pub(crate) first: usize,
}

impl<S> Rows<'_, S> {
    #[inline(always)]
    pub(crate) fn row_mut(&mut self, x: usize, y: usize, len: usize) -> &mut [S] {
        &mut self.samples[(y - self.first) * self.stride + x..][..len]
    }
}

/// `len` times `value`, or [`Error::TooLarge`] when there is no memory for it.
pub(crate) fn filled<T: Clone>(len: usize, value: T) -> Result<Vec<T>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    out.resize(len, value);
    Ok(out)
}

/// [`filled`] with zeros that cost nothing until they are used, as systems give memory that way.
pub(crate) fn zeroed<T: Clone + Default>(len: usize) -> Result<Vec<T>, Error> {
    // `vec!` has no way to tell that there is not enough
    let mut probe = Vec::<T>::new();
    probe.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    drop(probe);
    Ok(vec![T::default(); len])
}
