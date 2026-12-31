//! Which references a block is predicted from (5.11.25 of the specification).

use core::cmp::Ordering;

use super::super::cdf::Moves;
use super::super::header::{SLOTS, Segment};
use super::super::symbols::Symbols;

const LAST: i8 = 1;
const LAST_2: i8 = 2;
const LAST_3: i8 = 3;
const GOLDEN: i8 = 4;
const BACKWARD: i8 = 5;
const BACKWARD_2: i8 = 6;
const LATEST: i8 = 7;
/// Those of a block that is predicted from its own frame.
pub(in super::super) const NONE: [i8; 2] = [0, -1];

/// The references of the blocks above and at the left, where there are any.
#[derive(Clone, Copy)]
pub(super) struct Beside(pub(super) [Option<[i8; 2]>; 2]);

impl Beside {
    fn both(self) -> Option<[[i8; 2]; 2]> {
        let [above, left] = self.0;
        above.zip(left).map(|(above, left)| [above, left])
    }

    fn any(self) -> Option<[i8; 2]> {
        self.0[0].or(self.0[1])
    }

    /// Which statistics tell whether a block is predicted from another frame.
    pub(super) fn copied_context(self) -> usize {
        if let Some(both) = self.both() {
            match both.iter().filter(|block| is_own(block)).count() {
                2 => 3,
                count => count,
            }
        } else {
            2 * usize::from(self.any().is_some_and(|block| is_own(&block)))
        }
    }

    /// Which ones tell whether there are two references.
    fn two_context(self) -> usize {
        let Some(both) = self.both() else {
            return match self.any() {
                Some(block) if has_two(&block) => 3,
                Some(block) => usize::from(is_later(block[0])),
                None => 1,
            };
        };
        let later = both.map(|block| is_later(block[0]));
        match both.map(|block| has_two(&block)) {
            [false, false] => usize::from(later[0] != later[1]),
            [true, true] => 4,
            [two, _] => {
                let one = usize::from(two);
                2 + usize::from(later[one] || is_own(&both[one]))
            }
        }
    }

    /// Which ones tell whether two references are on both sides in time.
    fn sides_context(self) -> usize {
        let one_way = |block: &[i8; 2]| is_later(block[0]) == is_later(block[1]);
        let Some(both) = self.both() else {
            return match self.any() {
                Some(block) if has_two(&block) => 4 * usize::from(one_way(&block)),
                _ => 2,
            };
        };
        if let Some(own) = both.iter().position(is_own) {
            let other = &both[1 - own];
            return if has_two(other) {
                1 + 2 * usize::from(one_way(other))
            } else {
                2
            };
        }
        let [above, left] = &both;
        let alike = usize::from(is_later(above[0]) == is_later(left[0]));
        match (has_two(above), has_two(left)) {
            (false, false) => 1 + 2 * alike,
            (true, true) => match (one_way(above), one_way(left)) {
                (false, false) => 0,
                (true, true) => 3 + usize::from((above[0] == BACKWARD) == (left[0] == BACKWARD)),
                _ => 2,
            },
            (two, _) => {
                if one_way(if two { above } else { left }) {
                    3 + alike
                } else {
                    1
                }
            }
        }
    }

    /// Which ones tell one group of references from another: whether the first is used less, as
    /// often or more.
    fn compare(self, first: &[i8], second: &[i8]) -> usize {
        // four bits for each
        let mut used = 0_u32;
        for reference in self.0.into_iter().flatten().flatten() {
            used += 1 << (4 * u32::from(reference.max(0).unsigned_abs()));
        }
        let count = |group: &[i8]| -> u32 {
            let own = group.iter().map(|one| used >> (4 * one) & 15);
            own.sum()
        };
        match count(first).cmp(&count(second)) {
            Ordering::Less => 0,
            Ordering::Equal => 1,
            Ordering::Greater => 2,
        }
    }

    fn early(self) -> usize {
        self.compare(&[LAST, LAST_2], &[LAST_3, GOLDEN])
    }

    fn earliest(self) -> usize {
        self.compare(&[LAST], &[LAST_2])
    }

    fn golden(self) -> usize {
        self.compare(&[LAST_3], &[GOLDEN])
    }

    fn latest(self) -> usize {
        self.compare(&[BACKWARD, BACKWARD_2], &[LATEST])
    }

    fn backward(self) -> usize {
        self.compare(&[BACKWARD], &[BACKWARD_2])
    }

    fn sides(self) -> usize {
        self.compare(
            &[LAST, LAST_2, LAST_3, GOLDEN],
            &[BACKWARD, BACKWARD_2, LATEST],
        )
    }

    /// Reads the references of a block that may have `two`.
    pub(super) fn read(
        self,
        symbols: &mut Symbols<'_>,
        moves: &mut Moves,
        segment: &Segment,
        two: bool,
    ) -> [i8; 2] {
        if let Some(reference) = segment.reference {
            return [reference, NONE[1]];
        }
        if segment.skip || segment.global {
            return [LAST, NONE[1]];
        }
        if !two || !symbols.flag(&mut moves.two[self.two_context()]) {
            return [self.read_one(symbols, moves), NONE[1]];
        }
        if symbols.flag(&mut moves.both_ways[self.sides_context()]) {
            self.read_both_ways(symbols, moves)
        } else {
            self.read_one_way(symbols, moves)
        }
    }

    fn read_one(self, symbols: &mut Symbols<'_>, moves: &mut Moves) -> i8 {
        let mut read = |context: usize, at: usize| symbols.flag(&mut moves.single[context][at]);
        if read(self.sides(), 0) {
            if read(self.latest(), 1) {
                LATEST
            } else if read(self.backward(), 5) {
                BACKWARD_2
            } else {
                BACKWARD
            }
        } else if read(self.early(), 2) {
            if read(self.golden(), 4) {
                GOLDEN
            } else {
                LAST_3
            }
        } else if read(self.earliest(), 3) {
            LAST_2
        } else {
            LAST
        }
    }

    fn read_both_ways(self, symbols: &mut Symbols<'_>, moves: &mut Moves) -> [i8; 2] {
        let mut read = |context: usize, at: usize| symbols.flag(&mut moves.first[context][at]);
        let first = if read(self.early(), 0) {
            if read(self.golden(), 2) {
                GOLDEN
            } else {
                LAST_3
            }
        } else if read(self.earliest(), 1) {
            LAST_2
        } else {
            LAST
        };
        let mut read = |context: usize, at: usize| symbols.flag(&mut moves.second[context][at]);
        let second = if read(self.latest(), 0) {
            LATEST
        } else if read(self.backward(), 1) {
            BACKWARD_2
        } else {
            BACKWARD
        };
        [first, second]
    }

    fn read_one_way(self, symbols: &mut Symbols<'_>, moves: &mut Moves) -> [i8; 2] {
        let mut read =
            |context: usize, at: usize| symbols.flag(&mut moves.one_way_reference[context][at]);
        if read(self.sides(), 0) {
            [BACKWARD, LATEST]
        } else if !read(self.compare(&[LAST_2], &[LAST_3, GOLDEN]), 1) {
            [LAST, LAST_2]
        } else if read(self.golden(), 2) {
            [LAST, GOLDEN]
        } else {
            [LAST, LAST_3]
        }
    }
}

/// Whether the references are of a block that needs no other frame.
fn is_own(references: &[i8; 2]) -> bool {
    references[0] <= 0
}

fn has_two(references: &[i8; 2]) -> bool {
    references[1] > 0
}

/// Whether a reference is usually shown later.
fn is_later(reference: i8) -> bool {
    (BACKWARD..SLOTS as i8).contains(&reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_compared_by_how_often_they_are_used() {
        let beside = Beside([Some([LAST, LATEST]), Some([LATEST, NONE[1]])]);
        assert_eq!(beside.latest(), 0);
        assert_eq!(beside.earliest(), 2);
        assert_eq!(beside.golden(), 1);
        assert_eq!(Beside([None; 2]).sides(), 1);
    }
}
