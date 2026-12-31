//! Memory of pictures that nobody has any more, for the next ones.

use alloc::vec::Vec;

use super::layout::{Chroma, Layout};
use super::sample::{Picture, Sample};
use crate::Error;
use crate::frame::Planes;

/// The pictures so far, which are all alike.
#[derive(Default)]
pub(crate) struct Pool(Vec<Picture>);

impl Pool {
    /// How much is kept that nobody has.
    pub(crate) const SPARES: usize = 3;

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// Remembers a picture, to take its memory when it is free.
    pub(crate) fn add(&mut self, picture: &Picture) {
        let mut spares = 0;
        self.0.retain(|picture| {
            spares += usize::from(picture.is_free());
            spares <= Self::SPARES
        });
        self.0.push(picture.clone());
    }

    /// Samples for a picture of a size, with any values.
    pub(crate) fn planes<S: Sample>(
        &mut self,
        chroma: Chroma,
        depth: u8,
        size: (usize, usize),
    ) -> Result<Planes<S>, Error> {
        for at in (0..self.0.len()).rev() {
            match S::free(self.0.swap_remove(at)) {
                Ok(planes) => return Ok(planes),
                Err(picture) => self.0.push(picture),
            }
        }
        Layout::planes(chroma, depth, size)
    }
}
