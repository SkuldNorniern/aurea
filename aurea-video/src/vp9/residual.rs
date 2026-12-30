//! Coefficients (6.4.24 to 6.4.26 of the specification).

use super::chances::{Coefficients, TokenCounts};
use super::tables::chances::PARETO;
use super::tables::scan::*;
use crate::common::bool::BoolDecoder;

/// Bands of the first coefficients in 4 by 4, and in larger ones. All after them are in the last.
const SMALL_BANDS: [u8; 16] = [0, 1, 1, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 5, 5, 5];
const BANDS: [u8; 21] = [
    0, 1, 1, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
];

/// What the extra bits of large coefficients are coded with, and what they are added to.
const EXTRA: [(&[u8], i32); 6] = [
    (&[159], 5),
    (&[165, 145], 7),
    (&[173, 148, 140], 11),
    (&[176, 155, 140, 135], 19),
    (&[180, 157, 141, 134, 130], 35),
    (
        &[
            255, 255, 255, 255, 254, 254, 254, 252, 249, 243, 230, 196, 177, 153, 140, 133, 130,
            129,
        ],
        67,
    ),
];

/// Chances of what coefficients above 1 are, by the one that there is one.
static LARGE: [[u8; 8]; 256] = {
    let mut all = [[0; 8]; 256];
    let mut chance = 1;
    while chance < 256 {
        let row = (chance - 1) / 2;
        let mut at = 0;
        while at < 8 {
            all[chance][at] = if chance & 1 == 1 {
                PARETO[row][at]
            } else {
                ((PARETO[row][at] as u16 + PARETO[row + 1][at] as u16) >> 1) as u8
            };
            at += 1;
        }
        chance += 1;
    }
    all
};

/// A coefficient's place.
#[derive(Clone, Copy)]
struct Step {
    /// Down the columns first, as transforms take them.
    place: u16,
    /// The ones before it that tell its context, as places in the same way.
    near: [u16; 2],
}

/// The steps of a scan over `side` by `side` coefficients. `ways` tells whether contexts are from
/// above, and from the left.
const fn steps<const N: usize>(scan: &[u16; N], side: usize, ways: (bool, bool)) -> [Step; N] {
    let mut steps = [Step {
        place: 0,
        near: [0; 2],
    }; N];
    let mut at = 1;
    while at < N {
        let (row, column) = (scan[at] as usize / side, scan[at] as usize % side);
        let above = if row > 0 { column * side + row - 1 } else { 0 };
        let left = if column > 0 {
            (column - 1) * side + row
        } else {
            0
        };
        let near = if row > 0 && column > 0 {
            match ways {
                (true, false) => [above, above],
                (false, true) => [left, left],
                _ => [above, left],
            }
        } else if row > 0 {
            [above, above]
        } else {
            [left, left]
        };
        steps[at] = Step {
            place: (column * side + row) as u16,
            near: [near[0] as u16, near[1] as u16],
        };
        at += 1;
    }
    steps
}

static STEPS_4: [[Step; 16]; 3] = [
    steps(&BOTH_4, 4, (true, true)),
    steps(&ROWS_4, 4, (false, true)),
    steps(&COLUMNS_4, 4, (true, false)),
];
static STEPS_8: [[Step; 64]; 3] = [
    steps(&BOTH_8, 8, (true, true)),
    steps(&ROWS_8, 8, (false, true)),
    steps(&COLUMNS_8, 8, (true, false)),
];
static STEPS_16: [[Step; 256]; 3] = [
    steps(&BOTH_16, 16, (true, true)),
    steps(&ROWS_16, 16, (false, true)),
    steps(&COLUMNS_16, 16, (true, false)),
];
static STEPS_32: [Step; 1024] = steps(&BOTH_32, 32, (true, true));

/// Which transforms a block has: those of sines down or across in the place of cosines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Kernel {
    pub(super) down: bool,
    pub(super) across: bool,
}

impl Kernel {
    /// That of an intra mode.
    pub(super) const fn of(mode: u8) -> Self {
        Self {
            down: matches!(mode, 1 | 4 | 5 | 8 | 9),
            across: matches!(mode, 2 | 4 | 6 | 7 | 9),
        }
    }
}

fn scan(size: u8, kernel: Kernel) -> &'static [Step] {
    let order = match (kernel.down, kernel.across) {
        (true, false) => 1,
        (false, true) => 2,
        _ => 0,
    };
    match size {
        0 => &STEPS_4[order],
        1 => &STEPS_8[order],
        2 => &STEPS_16[order],
        _ => &STEPS_32,
    }
}

/// The coefficients of one transform, by column and then row, times their steps. All are 0 between
/// blocks.
pub(super) struct Room {
    pub(super) values: [i32; 1024],
    /// What each counts for in the context of later ones.
    weights: [u8; 1024],
}

impl Room {
    pub(super) const fn new() -> Self {
        Self {
            values: [0; 1024],
            weights: [0; 1024],
        }
    }
}

/// What was read of a transform.
#[derive(Clone, Copy, Debug)]
pub(super) struct Extent {
    /// How many coefficients there were, with the zeros between them.
    pub(super) count: usize,
    /// No coefficient has a place with other bits.
    pub(super) places: usize,
}

/// Where the coefficients of a transform are read from.
pub(super) struct Source<'a, 'b> {
    pub(super) bools: &'b mut BoolDecoder<'a>,
    pub(super) chances: &'b Coefficients,
    pub(super) counts: &'b mut TokenCounts,
    pub(super) depth: u8,
}

impl Source<'_, '_> {
    /// Reads the coefficients of a transform into `room`. `quantizer` has the steps of the first one
    /// and the others.
    pub(super) fn read(
        &mut self,
        (size, kernel): (u8, Kernel),
        context: usize,
        quantizer: [i32; 2],
        room: &mut Room,
    ) -> Extent {
        let scan = scan(size, kernel);
        let small = size == 0;
        let half = u32::from(size == 3);
        let mut context = context;
        let mut places = 0;
        let mut factor = quantizer[0];
        let mut at = 0;
        // whether there can be an end here: not after a zero
        let mut can_end = true;
        while let Some(step) = scan.get(at) {
            let band = if small {
                SMALL_BANDS[at]
            } else {
                BANDS.get(at).copied().unwrap_or(5)
            };
            if at > 0 {
                let [one, other] = step.near.map(|near| room.weights[usize::from(near) % 1024]);
                context = usize::from((1 + one + other) >> 1);
            }
            let band = usize::from(band);
            let chances = &self.chances[band][context];
            let counts = &mut self.counts[band][context];
            if can_end {
                let more = self.bools.get(chances[0]);
                counts.more[usize::from(more)] += 1;
                if !more {
                    break;
                }
            }
            let place = usize::from(step.place) % 1024;
            at += 1;
            can_end = self.bools.get(chances[1]);
            if !can_end {
                counts.values[0] += 1;
                room.weights[place] = 0;
                factor = quantizer[1];
                continue;
            }
            let (value, weight) = if self.bools.get(chances[2]) {
                counts.values[2] += 1;
                self.large(chances[2])
            } else {
                counts.values[1] += 1;
                (1, 1)
            };
            room.weights[place] = weight;
            let value = value.wrapping_mul(factor) >> half;
            room.values[place] = if self.bools.flag() { -value } else { value };
            places |= place;
            factor = quantizer[1];
        }
        Extent { count: at, places }
    }

    /// A coefficient above 1, and what it counts for.
    fn large(&mut self, chance: u8) -> (i32, u8) {
        let chances = &LARGE[usize::from(chance)];
        let bools = &mut *self.bools;
        if !bools.get(chances[0]) {
            if !bools.get(chances[1]) {
                return (2, 2);
            }
            return (3 + i32::from(bools.get(chances[2])), 3);
        }
        let extra = if !bools.get(chances[3]) {
            usize::from(bools.get(chances[4]))
        } else if !bools.get(chances[5]) {
            2 + usize::from(bools.get(chances[6]))
        } else {
            4 + usize::from(bools.get(chances[7]))
        };
        let (mut chances, start) = EXTRA[extra];
        if extra == 5 {
            // the first ones are only there in deep samples
            chances = &chances[12 - usize::from(self.depth)..];
        }
        let bits = chances
            .iter()
            .fold(0, |bits, &chance| bits << 1 | i32::from(bools.get(chance)));
        (start + bits, if extra < 2 { 4 } else { 5 })
    }
}
