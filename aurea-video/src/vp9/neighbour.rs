//! Contexts from the blocks above and to the left (9.3.2 of the specification). It does not matter
//! which is which.

use super::block::{Cell, Pair};
use super::chances::Pairing;

const LAST: i8 = 1;
const GOLDEN: i8 = 2;

/// The blocks above and to the left, as far as there are any.
#[derive(Clone, Copy)]
pub(super) struct Neighbours<'a> {
    pub(super) above: Option<&'a Cell>,
    pub(super) left: Option<&'a Cell>,
}

fn is_intra(pair: Pair) -> bool {
    pair[0] <= 0
}

fn is_single(pair: Pair) -> bool {
    pair[1] <= 0
}

fn has(pair: Pair, reference: i8) -> usize {
    usize::from(pair.contains(&reference))
}

fn is(pair: Pair, reference: i8) -> usize {
    usize::from(pair[0] == reference)
}

impl<'a> Neighbours<'a> {
    fn both(self) -> [Option<&'a Cell>; 2] {
        [self.above, self.left]
    }

    fn pairs(&self) -> (Option<Pair>, Option<Pair>) {
        let [above, left] = self.both().map(|cell| cell.map(|cell| cell.references));
        // one alone comes first
        if above.is_none() {
            (left, None)
        } else {
            (above, left)
        }
    }

    pub(super) fn skip(self) -> usize {
        let cells = self.both().into_iter().flatten();
        cells.filter(|cell| cell.skip).count()
    }

    /// `most` is the largest transform there could be.
    pub(super) fn transform(self, most: u8) -> usize {
        let of = |cell: &Cell| if cell.skip { most } else { cell.transform };
        let (above, left) = match self.both().map(|cell| cell.map(of)) {
            [Some(above), Some(left)] => (above, left),
            [Some(one), None] | [None, Some(one)] => (one, one),
            [None, None] => (most, most),
        };
        usize::from(above + left > most)
    }

    pub(super) fn is_inter(&self) -> usize {
        match self.pairs() {
            (Some(one), Some(other)) => match (is_intra(one), is_intra(other)) {
                (true, true) => 3,
                (false, false) => 0,
                _ => 1,
            },
            (Some(one), None) => 2 * usize::from(is_intra(one)),
            _ => 0,
        }
    }

    pub(super) fn filter(self) -> usize {
        let of = |cell: Option<&Cell>| cell.filter(|cell| cell.is_inter()).map(|cell| cell.filter);
        match self.both().map(of) {
            [Some(above), Some(left)] if above == left => above.into(),
            [Some(one), None] | [None, Some(one)] => one.into(),
            _ => 3,
        }
    }

    /// Whether two references are used at once.
    pub(super) fn compound(&self, fixed: i8) -> usize {
        let alone = |pair: Pair| 2 + usize::from(pair[0] == fixed || is_intra(pair));
        match self.pairs() {
            (Some(one), Some(other)) => match (is_single(one), is_single(other)) {
                (true, true) => is(one, fixed) ^ is(other, fixed),
                (true, false) => alone(one),
                (false, true) => alone(other),
                (false, false) => 4,
            },
            (Some(one), None) if is_single(one) => is(one, fixed),
            (Some(_), None) => 3,
            _ => 1,
        }
    }

    /// Which reference goes with the fixed one. `at` tells where in a pair it is.
    pub(super) fn compound_reference(&self, pairing: Pairing, at: usize) -> usize {
        let of = |pair: Pair| if is_single(pair) { pair[0] } else { pair[at] };
        let second = pairing.others[1];
        match self.pairs() {
            (Some(one), Some(other)) => match (is_intra(one), is_intra(other)) {
                (true, true) => 2,
                (true, false) => 1 + 2 * usize::from(of(other) != second),
                (false, true) => 1 + 2 * usize::from(of(one) != second),
                (false, false) => {
                    let single = [one, other].map(is_single);
                    compound_of_two([of(one), of(other)], single, pairing)
                }
            },
            (Some(one), None) if is_intra(one) => 2,
            (Some(one), None) => {
                let weight = if is_single(one) { 3 } else { 4 };
                weight * usize::from(of(one) != second)
            }
            _ => 2,
        }
    }

    /// Whether the only reference is another than the last picture.
    pub(super) fn single_first(&self) -> usize {
        let alone = |pair: Pair| {
            if is_single(pair) {
                4 * is(pair, LAST)
            } else {
                1 + has(pair, LAST)
            }
        };
        match self.pairs() {
            (Some(one), Some(other)) => match (is_intra(one), is_intra(other)) {
                (true, true) => 2,
                (true, false) => alone(other),
                (false, true) => alone(one),
                (false, false) => first_of_two(one, other),
            },
            (Some(one), None) if !is_intra(one) => alone(one),
            _ => 2,
        }
    }

    /// Whether the only reference is the alternate one, not the golden one.
    pub(super) fn single_second(&self) -> usize {
        match self.pairs() {
            (Some(one), Some(other)) => match (is_intra(one), is_intra(other)) {
                (true, true) => 2,
                (true, false) => second_beside_intra(other),
                (false, true) => second_beside_intra(one),
                (false, false) => second_of_two(one, other),
            },
            (Some(one), None) => match (is_intra(one), is_single(one)) {
                (true, _) => 2,
                (_, true) if one[0] == LAST => 2,
                (_, true) => 4 * is(one, GOLDEN),
                (_, false) => 3 * has(one, GOLDEN),
            },
            _ => 2,
        }
    }
}

fn compound_of_two([one, other]: [i8; 2], single: [bool; 2], pairing: Pairing) -> usize {
    let [first, second] = pairing.others;
    if one == other && one == second {
        return 0;
    }
    match single {
        [true, true] => {
            let mixed = [one, other] == [pairing.fixed, first];
            if mixed || [other, one] == [pairing.fixed, first] {
                4
            } else if one == other {
                3
            } else {
                1
            }
        }
        [false, false] => {
            if one == other {
                4
            } else {
                2
            }
        }
        [one_single, _] => {
            let (single, double) = if one_single {
                (one, other)
            } else {
                (other, one)
            };
            match (double == second, single == second) {
                (true, false) => 1,
                (false, true) => 2,
                _ => 4,
            }
        }
    }
}

/// The pair with one reference, then the one with two.
fn sorted(one: Pair, other: Pair) -> (Pair, Pair) {
    if is_single(one) {
        (one, other)
    } else {
        (other, one)
    }
}

fn first_of_two(one: Pair, other: Pair) -> usize {
    match (is_single(one), is_single(other)) {
        (true, true) => 2 * (is(one, LAST) + is(other, LAST)),
        (false, false) => 1 + (has(one, LAST) | has(other, LAST)),
        _ => {
            let (single, double) = sorted(one, other);
            3 * is(single, LAST) + has(double, LAST)
        }
    }
}

fn second_beside_intra(pair: Pair) -> usize {
    if !is_single(pair) {
        1 + 2 * has(pair, GOLDEN)
    } else if pair[0] == LAST {
        3
    } else {
        4 * is(pair, GOLDEN)
    }
}

fn second_of_two(one: Pair, other: Pair) -> usize {
    match (is_single(one), is_single(other)) {
        (true, true) => match (one[0], other[0]) {
            (LAST, LAST) => 3,
            (LAST, _) => 4 * is(other, GOLDEN),
            (_, LAST) => 4 * is(one, GOLDEN),
            _ => 2 * (is(one, GOLDEN) + is(other, GOLDEN)),
        },
        (false, false) if one == other => 3 * has(one, GOLDEN),
        (false, false) => 2,
        _ => {
            let (single, double) = sorted(one, other);
            match single[0] {
                GOLDEN => 3 + has(double, GOLDEN),
                LAST => 1 + 2 * has(double, GOLDEN),
                _ => has(double, GOLDEN),
            }
        }
    }
}
