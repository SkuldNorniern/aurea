//! Motion of the same place in another picture (8.5.3.2.8 and 8.5.3.2.9 of the specification).

use super::super::picture::{Kept, Motion};
use super::super::reader::Reader;
use super::Part;
use super::predict::scaled;
use crate::common::block::Vector;

impl Reader<'_> {
    /// The vector for a list and one of its references.
    pub(super) fn collocated(&self, part: Part, to: (usize, u8)) -> Option<Vector> {
        let kept = self.slice.collocated.as_deref()?;
        let sequence = &self.slice.sequence;
        let columns = sequence.width.div_ceil(16);
        let at = |x: usize, y: usize| {
            let motion = kept.motion.get(y / 16 * columns + x / 16)?;
            self.moved(kept, motion, to)
        };
        let (right, below) = (part.x + part.width, part.y + part.height);
        let is_near = part.y >> sequence.units.1 == below >> sequence.units.1;
        let is_inside = below < sequence.height && right < sequence.width;
        let mut found = None;
        if is_near && is_inside {
            found = at(right, below);
        }
        found.or_else(|| at(part.x + part.width / 2, part.y + part.height / 2))
    }

    /// The motion for the first reference of each list.
    pub(super) fn collocated_both(&self, part: Part, is_two: bool) -> Option<Motion> {
        let mut motion = Motion::NONE;
        for list in 0..1 + usize::from(is_two) {
            let slot = self.slice.lists[list][0];
            if let Some(vector) = self.collocated(part, (list, slot)) {
                motion.refs[list] = 0;
                motion.slots[list] = slot;
                motion.vectors[list] = vector;
            }
        }
        (motion != Motion::NONE).then_some(motion)
    }

    fn moved(&self, kept: &Kept, motion: &Motion, (list, slot): (usize, u8)) -> Option<Vector> {
        let from = match (motion.has(0), motion.has(1)) {
            (false, false) => return None,
            (false, true) => 1,
            (true, false) => 0,
            (true, true) if self.slice.is_forward => list,
            // the list that the other picture is not of
            (true, true) => 1 - self.slice.header.collocated.0,
        };
        let own = kept.moments.get(usize::from(motion.slots[from]))?;
        let is_long = self.slice.moments[usize::from(slot)].is_long;
        if own.is_long != is_long {
            return None;
        }
        let vector = motion.vectors[from];
        let (own, step) = (kept.order.wrapping_sub(own.order), self.step(slot));
        if is_long || own == step {
            return Some(vector);
        }
        Some(scaled(vector, own, step))
    }
}
