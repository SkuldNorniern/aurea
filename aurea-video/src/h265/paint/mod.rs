//! Turns blocks into samples.

mod inter;
mod intra;
mod residual;
mod transform;

use alloc::sync::Arc;
use alloc::vec::Vec;

use self::inter::Room;
use self::residual::Residuals;
use super::map::Unit;
use super::queue::{Op, Residual};
use super::wave::Read;
use crate::Error;
use crate::common::lane::Short;
use crate::common::sample::Sample;
use crate::frame::Planes;

/// Rows of a plane that one thread changes.
pub(super) struct Rows<'a, S> {
    pub(super) samples: &'a mut [S],
    pub(super) stride: usize,
    pub(super) first: usize,
}

impl<S> Rows<'_, S> {
    /// Where the sample at a place of the plane is.
    #[inline(always)]
    pub(super) const fn at(&self, x: usize, y: usize) -> usize {
        (y - self.first) * self.stride + x
    }

    /// The rows from a place of the plane on.
    #[inline(always)]
    fn from(&mut self, x: usize, y: usize) -> impl Iterator<Item = &mut [S]> {
        let at = self.at(x, y);
        self.samples[at..].chunks_mut(self.stride)
    }
}

/// A row of tree units that is painted.
pub(super) struct Canvas<'a, S> {
    pub(super) planes: [Rows<'a, S>; 3],
    /// The samples above it, before they are smoothed.
    pub(super) above: [Vec<S>; 3],
}

pub(super) struct Painter<'a, S> {
    read: Read<'a>,
    references: &'a [Option<Arc<Planes<S>>>],
    residuals: Residuals,
    room: Room<S>,
}

impl<'a, S: Sample> Painter<'a, S> {
    pub(super) fn new(read: Read<'a>, references: &'a [Option<Arc<Planes<S>>>]) -> Self {
        Self {
            read,
            references,
            residuals: Residuals::new(),
            room: Room::new(),
        }
    }

    /// Paints the blocks of a tree unit that need nothing of this picture.
    pub(super) fn inter(&mut self, out: &mut Canvas<'_, S>, unit: &Unit) -> Result<(), Error> {
        let ops = &self.read.queue.inter[unit.from[0] as usize..unit.to[0] as usize];
        for op in ops {
            self.paint(out, unit, op, false)?;
        }
        Ok(())
    }

    /// Paints those that need the samples beside them.
    pub(super) fn intra(&mut self, out: &mut Canvas<'_, S>, unit: &Unit) -> Result<(), Error> {
        let ops = &self.read.queue.intra[unit.from[1] as usize..unit.to[1] as usize];
        for op in ops {
            self.paint(out, unit, op, true)?;
        }
        Ok(())
    }

    fn paint(
        &mut self,
        out: &mut Canvas<'_, S>,
        unit: &Unit,
        op: &Op,
        is_intra: bool,
    ) -> Result<(), Error> {
        match op {
            Op::Predict(block) => self.predict(out, unit, *block)?,
            Op::Intra(block) => intra::predict(&self.read, out, block),
            Op::Residual(block) => {
                let rows = &mut out.planes[usize::from(block.plane)];
                self.residuals.add(&self.read, rows, block, is_intra);
            }
            Op::Raw(block) => self.raw(out, block),
        }
        Ok(())
    }

    /// Samples that are stored as they are.
    fn raw(&self, out: &mut Canvas<'_, S>, block: &Residual) {
        let (across, down) = self.read.sequence.shifts(block.plane.into());
        let width = 1 << block.size;
        let height = usize::from(block.count) / width;
        debug_assert_eq!(height, (width << across) >> down);
        let words = self.read.queue.words[block.from as usize..].chunks(width);
        let rows = out.planes[usize::from(block.plane)].from(block.x.into(), block.y.into());
        for (out, words) in rows.zip(words).take(height) {
            for (out, &word) in out.iter_mut().zip(words) {
                *out = S::of(word as i32);
            }
        }
    }
}

/// Stores the first samples of a lane where there is no place for all.
#[inline(always)]
pub(super) fn put<S: Sample>(lane: Short, out: &mut [S]) {
    if let Some(out) = out.first_chunk_mut::<8>() {
        S::store(lane, out);
        return;
    }
    let mut whole = [S::default(); 8];
    S::store(lane, &mut whole);
    for (out, value) in out.iter_mut().zip(whole) {
        *out = value;
    }
}
