//! Memory of pictures that nobody has any more, for the next ones.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::levels::Queue;
use super::picture::{Kept, Motion, motion};
use super::sets::Sequence;
use crate::Error;
use crate::common::layout::Layout;
use crate::common::sample::{Picture, Sample};
use crate::frame::Planes;

/// How much is kept that nobody has.
const SPARES: usize = 3;

/// Everything of the pictures so far, which are all alike.
#[derive(Default)]
pub(super) struct Pool {
    pictures: Vec<Picture>,
    motions: Vec<Arc<Vec<Motion>>>,
    queues: Vec<Queue>,
}

impl Pool {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Remembers a picture, to take its memory when it is free.
    pub(super) fn add(&mut self, kept: &Kept) {
        let mut spares = 0;
        self.pictures.retain(|picture| {
            spares += usize::from(picture.is_free());
            spares <= SPARES
        });
        let mut spares = 0;
        self.motions.retain(|motion| {
            spares += usize::from(Arc::strong_count(motion) == 1);
            spares <= SPARES
        });
        self.pictures.push(kept.picture.clone());
        self.motions.push(Arc::clone(&kept.motion));
    }

    pub(super) fn add_queues(&mut self, queues: Vec<Queue>) {
        self.queues = queues;
    }

    pub(super) fn queue(&mut self) -> Queue {
        let mut queue = self.queues.pop().unwrap_or_default();
        queue.words.clear();
        queue
    }

    /// Samples for a picture of `sequence`, with any values.
    pub(super) fn planes<S: Sample>(&mut self, sequence: &Sequence) -> Result<Planes<S>, Error> {
        for at in (0..self.pictures.len()).rev() {
            match S::free(self.pictures.swap_remove(at)) {
                Ok(planes) => return Ok(planes),
                Err(picture) => self.pictures.push(picture),
            }
        }
        let size = (16 * sequence.columns, 16 * sequence.rows);
        Layout::planes(sequence.chroma, sequence.depth, size)
    }

    /// Motion of so many macroblocks, of any kind.
    pub(super) fn motion(&mut self, count: usize) -> Result<Vec<Motion>, Error> {
        for at in (0..self.motions.len()).rev() {
            match Arc::try_unwrap(self.motions.swap_remove(at)) {
                Ok(motion) => return Ok(motion),
                Err(motion) => self.motions.push(motion),
            }
        }
        motion(count)
    }
}
