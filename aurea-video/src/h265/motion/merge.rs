//! Motion that is taken from blocks beside one (8.5.3.2.2 to 8.5.3.2.5 of the specification).

use super::super::picture::Motion;
use super::super::reader::Reader;
use super::super::slice::Kind;
use super::super::tree::Cut;
use super::Part;
use crate::Error;
use crate::common::block::Vector;

/// Which two of the motions so far make another one.
const PAIRS: [(usize, usize); 12] = [
    (0, 1),
    (1, 0),
    (0, 2),
    (2, 0),
    (1, 2),
    (2, 1),
    (0, 3),
    (3, 0),
    (1, 3),
    (3, 1),
    (2, 3),
    (3, 2),
];

/// The motions so far.
struct Found {
    all: [Motion; 5],
    count: usize,
}

impl Found {
    fn add(&mut self, motion: Motion) {
        self.all[self.count] = motion;
        self.count += 1;
    }
}

impl Reader<'_> {
    /// The motion of a number.
    pub(super) fn merged(&self, part: Part, number: usize) -> Result<Motion, Error> {
        let level = self.slice.settings.merges;
        // small units may have the same for all parts
        let shared = level > 2 && self.cell.size == 3;
        let from = if shared { self.whole() } else { part };
        let mut motion = self.found(from, number, shared)?;
        if part.width + part.height == 12 && motion.has(0) && motion.has(1) {
            motion.refs[1] = -1;
            motion.slots[1] = 0;
            motion.vectors[1] = Vector::default();
        }
        Ok(motion)
    }

    fn found(&self, part: Part, number: usize, is_shared: bool) -> Result<Motion, Error> {
        let mut found = Found {
            all: [Motion::NONE; 5],
            count: 0,
        };
        self.near_all(part, is_shared, &mut found);
        if found.count > number {
            return Ok(found.all[number]);
        }
        let header = &self.slice.header;
        let is_two = header.kind == Kind::Two;
        // no more than are told may be found
        if found.count < header.merges
            && let Some(motion) = self.collocated_both(part, is_two)
        {
            found.add(motion);
        }
        if is_two && found.count > 1 && found.count < header.merges {
            self.pairs(&mut found);
        }
        if found.count > number {
            return Ok(found.all[number]);
        }
        let least = header.counts[0].min(if is_two { header.counts[1] } else { 16 });
        let still = number - found.count;
        let reference = if still < least { still } else { 0 };
        let mut motion = Motion::NONE;
        for list in 0..1 + usize::from(is_two) {
            motion.refs[list] = reference as i8;
            motion.slots[list] = self.slice.lists[list][reference];
        }
        Ok(motion)
    }

    /// Up to four of the blocks beside one.
    fn near_all(&self, part: Part, is_shared: bool, found: &mut Found) {
        let level = self.slice.settings.merges;
        let (x, y) = (part.x as isize, part.y as isize);
        let (right, below) = (x + part.width as isize, y + part.height as isize);
        let near = |at: (isize, isize)| {
            let is_same = x >> level == at.0 >> level && y >> level == at.1 >> level;
            if is_same { None } else { self.near(part, at) }
        };
        let is_second = part.number == 1 && !is_shared;
        let left = if is_second && matches!(self.cell.cut, Cut::Across(_)) {
            None
        } else {
            near((x - 1, below - 1))
        };
        found.extend(left);
        let top = if is_second && matches!(self.cell.cut, Cut::Down(_)) {
            None
        } else {
            near((right - 1, y - 1))
        };
        found.extend(top.filter(|_| top != left));
        let corner = near((right, y - 1));
        found.extend(corner.filter(|_| corner != top));
        let low = near((x - 1, below));
        found.extend(low.filter(|_| low != left));
        if found.count < 4 {
            let first = near((x - 1, y - 1));
            found.extend(first.filter(|_| first != left && first != top));
        }
    }

    /// Adds motions of the first list of one and the second list of another.
    fn pairs(&self, found: &mut Found) {
        let count = found.count;
        for (first, second) in PAIRS.into_iter().take(count * (count - 1)) {
            let (first, second) = (found.all[first], found.all[second]);
            if !first.has(0) || !second.has(1) {
                continue;
            }
            if first.slots[0] == second.slots[1] && first.vectors[0] == second.vectors[1] {
                continue;
            }
            found.add(Motion {
                vectors: [first.vectors[0], second.vectors[1]],
                refs: [first.refs[0], second.refs[1]],
                slots: [first.slots[0], second.slots[1]],
            });
            if found.count == self.slice.header.merges {
                return;
            }
        }
    }
}

impl Found {
    fn extend(&mut self, motion: Option<Motion>) {
        if let Some(motion) = motion {
            self.add(motion);
        }
    }
}
