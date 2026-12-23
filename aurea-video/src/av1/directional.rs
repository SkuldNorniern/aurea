//! Takes away ringing along the direction of each 8 by 8 samples: the constrained directional
//! enhancement filter (7.15 of the specification).

use super::frame::{Frame, Settings};
use super::header::CdefStrength;
use super::picture::Plane;

/// Stands for a sample out of the frame. So far from all others that it changes nothing.
const NONE: i16 = 1 << 14;
/// Samples across a [`Near`], and those before the block in it.
const SIDE: usize = 16;
const BEFORE: usize = 2;

/// The samples of a block and two around it. 16 bits hold every sum of them, with twice the lanes.
type Near = [i16; SIDE * 12];

/// How the samples of a block are filtered.
#[derive(Clone, Copy)]
struct Strength {
    primary: i32,
    secondary: i32,
    damping: u32,
    direction: usize,
    /// Whether the primary taps are alike.
    even: bool,
}

/// Filters `frame`, whose planes were `before`.
pub(super) fn filter(settings: &Settings, before: &[Plane], frame: &mut Frame) {
    let Some(cdef) = settings.header.cdef else {
        return;
    };
    let depth = settings.sequence.depth;
    for row in (0..settings.rows).step_by(2) {
        for column in (0..settings.columns).step_by(2) {
            let Some(set) = *frame.directional.at(column / 16, row / 16) else {
                continue;
            };
            let cells = &frame.cells;
            let skipped = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .all(|(x, y)| cells.at(column + x, row + y).skip);
            let strengths = cdef.strengths[usize::from(set)];
            if skipped || strengths == [CdefStrength::default(); 2] {
                continue;
            }
            let (direction, contrast) = direction(&before[0], 4 * column, 4 * row, depth);
            for (at, before) in before.iter().enumerate() {
                let strength = strengths[usize::from(at > 0)];
                let strength = if at == 0 {
                    Strength::of_luma(strength, cdef.damping, depth, direction, contrast)
                } else {
                    let direction = turned(direction, settings.shifts(1));
                    Strength::new(strength, cdef.damping - 1, depth, direction)
                };
                if strength.primary == 0 && strength.secondary == 0 {
                    continue;
                }
                let shifts = settings.shifts(at);
                let (columns, rows) = settings.units(at);
                let block = Block {
                    x: (4 * column) >> shifts.0,
                    y: (4 * row) >> shifts.1,
                    width: 8 >> shifts.0,
                    height: 8 >> shifts.1,
                };
                let near = block.near(before, (4 * columns, 4 * rows));
                block.filter(&mut frame.planes[at], &near, strength);
            }
        }
    }
}

/// The direction in chroma that has less samples one way.
fn turned(direction: usize, shifts: (u8, u8)) -> usize {
    match shifts {
        (1, 0) => [7, 0, 2, 4, 5, 6, 6, 6][direction],
        _ => direction,
    }
}

impl Strength {
    fn new(strength: CdefStrength, damping: u8, depth: u8, direction: usize) -> Self {
        let more = depth - 8;
        Self {
            primary: i32::from(strength.primary) << more,
            secondary: i32::from(strength.secondary) << more,
            damping: u32::from(damping + more),
            direction: if strength.primary == 0 { 0 } else { direction },
            even: strength.primary & 1 == 1,
        }
    }

    /// Less where the block has less contrast.
    fn of_luma(
        strength: CdefStrength,
        damping: u8,
        depth: u8,
        direction: usize,
        contrast: u32,
    ) -> Self {
        let mut own = Self::new(strength, damping, depth, direction);
        let by = (contrast >> 6).checked_ilog2().map_or(0, |by| by.min(12));
        own.primary = if contrast == 0 {
            0
        } else {
            (own.primary * (4 + by as i32) + 8) >> 4
        };
        own.even = (own.primary >> (depth - 8)) & 1 == 1;
        own
    }
}

struct Block {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl Block {
    fn near(&self, plane: &Plane, (width, height): (usize, usize)) -> Near {
        let mut near = [NONE; SIDE * 12];
        let left = self.x.min(BEFORE);
        let right = (width - self.x).min(self.width + BEFORE);
        for (at, out) in near.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
            let Some(row) = (self.y + at).checked_sub(BEFORE) else {
                continue;
            };
            if row >= height || at >= self.height + 2 * BEFORE {
                break;
            }
            let from = plane.row(self.x - left, row, left + right);
            for (out, &sample) in out[BEFORE - left..].iter_mut().zip(from) {
                *out = sample.cast_signed();
            }
        }
        near
    }

    fn filter(&self, plane: &mut Plane, near: &Near, strength: Strength) {
        /// From one sample to the two further ones, for each direction.
        const STEPS: [[isize; 2]; 8] = {
            const DOWN: isize = SIDE as isize;
            [
                [1 - DOWN, 2 - 2 * DOWN],
                [1, 2 - DOWN],
                [1, 2],
                [1, 2 + DOWN],
                [1 + DOWN, 2 + 2 * DOWN],
                [DOWN, 1 + 2 * DOWN],
                [DOWN, 2 * DOWN],
                [DOWN, 2 * DOWN - 1],
            ]
        };
        let primary = Tap::new(strength.primary, strength.damping);
        let secondary = Tap::new(strength.secondary, strength.damping);
        let weights = if strength.even { [3, 3] } else { [4, 2] };
        let along = STEPS[strength.direction];
        let beside = [
            STEPS[(strength.direction + 2) & 7],
            STEPS[(strength.direction + 6) & 7],
        ];
        for y in 0..self.height {
            let at = (y + BEFORE) * SIDE + BEFORE;
            let mut row = Row::new(near, at);
            for far in 0..2 {
                row.add(near, along[far], weights[far], primary);
                for beside in beside {
                    row.add(near, beside[far], 2 - far as i16, secondary);
                }
            }
            let out = plane.row_mut(self.x, self.y + y, self.width);
            row.finish(out);
        }
    }
}

/// How much a sample moves another.
#[derive(Clone, Copy)]
struct Tap {
    strength: i16,
    shift: u32,
}

impl Tap {
    fn new(strength: i32, damping: u32) -> Self {
        let by = strength.checked_ilog2().unwrap_or(0);
        Self {
            strength: strength as i16,
            shift: damping.saturating_sub(by).min(15),
        }
    }
}

/// Eight samples and what is added to them.
struct Row {
    at: usize,
    from: [i16; 8],
    sum: [i16; 8],
    least: [i16; 8],
    most: [i16; 8],
}

impl Row {
    fn new(near: &Near, at: usize) -> Self {
        let from = load(near, at);
        Self {
            at,
            from,
            sum: [0; 8],
            least: from,
            most: from,
        }
    }

    /// Adds the samples `step` away, before and after.
    #[inline(always)]
    fn add(&mut self, near: &Near, step: isize, weight: i16, tap: Tap) {
        if tap.strength == 0 {
            // it still limits the samples
            self.limit(near, step);
            return;
        }
        for step in [step, -step] {
            let other = load(near, self.at.wrapping_add_signed(step));
            for at in 0..8 {
                let by = other[at] - self.from[at];
                let size = by.abs();
                let less = (tap.strength - (size >> tap.shift)).max(0).min(size);
                // negative where the difference is
                let sign = by >> 15;
                self.sum[at] += weight * ((less ^ sign) - sign);
            }
        }
        self.limit(near, step);
    }

    #[inline(always)]
    fn limit(&mut self, near: &Near, step: isize) {
        for step in [step, -step] {
            let other = load(near, self.at.wrapping_add_signed(step));
            for at in 0..8 {
                let known = if other[at] == NONE {
                    self.from[at]
                } else {
                    other[at]
                };
                self.least[at] = self.least[at].min(known);
                self.most[at] = self.most[at].max(known);
            }
        }
    }

    fn finish(&self, out: &mut [u16]) {
        for (at, out) in out.iter_mut().enumerate() {
            let sum = self.sum[at];
            let value = self.from[at] + ((8 + sum + (sum >> 15)) >> 4);
            *out = value.clamp(self.least[at], self.most[at]) as u16;
        }
    }
}

#[inline(always)]
fn load(near: &Near, at: usize) -> [i16; 8] {
    let mut out = [0; 8];
    out.copy_from_slice(&near[at..at + 8]);
    out
}

/// The direction lines have in 8 by 8 samples of luma, and how much they stand out.
fn direction(plane: &Plane, x: usize, y: usize, depth: u8) -> (usize, u32) {
    // 840 over how many samples a line has
    const SHARES: [i32; 9] = [0, 840, 420, 280, 210, 168, 140, 120, 105];
    let mut sums = [[0_i32; 15]; 8];
    for i in 0..8 {
        for (j, &sample) in plane.row(x, y + i, 8).iter().enumerate() {
            let sample = i32::from(sample >> (depth - 8)) - 128;
            sums[0][i + j] += sample;
            sums[1][i + j / 2] += sample;
            sums[2][i] += sample;
            sums[3][3 + i - j / 2] += sample;
            sums[4][7 + i - j] += sample;
            sums[5][3 - i / 2 + j] += sample;
            sums[6][j] += sample;
            sums[7][i / 2 + j] += sample;
        }
    }
    let mut costs = [0; 8];
    for (at, (cost, sums)) in costs.iter_mut().zip(&sums).enumerate() {
        let square = |at: usize| sums[at] * sums[at];
        *cost = match at {
            2 | 6 => (0..8).map(square).sum::<i32>() * SHARES[8],
            0 | 4 => {
                let ends = (0..7).map(|at| (square(at) + square(14 - at)) * SHARES[at + 1]);
                ends.sum::<i32>() + square(7) * SHARES[8]
            }
            _ => {
                let ends = (0..3).map(|at| (square(at) + square(10 - at)) * SHARES[2 * at + 2]);
                ends.sum::<i32>() + (3..8).map(square).sum::<i32>() * SHARES[8]
            }
        };
    }
    let mut best = 0;
    for at in 1..8 {
        if costs[at] > costs[best] {
            best = at;
        }
    }
    let contrast = (costs[best] - costs[(best + 4) & 7]) >> 10;
    (best, contrast as u32)
}
