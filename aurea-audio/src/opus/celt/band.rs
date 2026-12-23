//! The shape of one band, of one channel or both.

use core::iter::zip;

use aurea_math::sqrt;

use super::allocation::{BIT, int};
use super::change::Change;
use super::shape::{read as read_shape, scale_to};
use super::split::{Halves, Kind, Whole};
use super::tables::{costs, pulses};
use crate::opus::range::Range;

/// The most amplitudes of a band.
pub(super) const WIDEST: usize = 176;

/// The next number of the noise that both sides agree on.
pub(super) fn next(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    *seed
}

/// Noise as amplitudes, not scaled.
pub(super) fn noise(seed: &mut u32) -> f32 {
    f32::from(i16::try_from(next(seed).cast_signed() >> 20).unwrap_or(0))
}

/// A shape to be read.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub(super) band: usize,
    /// As in [`Whole`].
    pub(super) size: i32,
    pub(super) bits: i32,
    pub(super) blocks: usize,
    /// The blocks to take from a lower band.
    pub(super) filled: u32,
    pub(super) gain: f32,
}

pub(super) struct Reader<'r, 'a> {
    pub(super) range: &'r mut Range<'a>,
    /// The bits left, in eighths.
    pub(super) left: i32,
    pub(super) seed: u32,
    pub(super) spread: usize,
}

impl Reader<'_, '_> {
    /// The place in `costs` of the pulses nearest to `bits` that can still be paid.
    fn afford(&mut self, costs: &[u8], bits: i32) -> usize {
        let cost = |place: usize| -> i32 {
            place
                .checked_sub(1)
                .map_or(0, |at| i32::from(costs[at]) + 1)
        };
        let above = 1 + costs.partition_point(|cost| i32::from(*cost) + 1 < bits);
        let mut place = above.min(costs.len());
        if bits - cost(place - 1) <= cost(place) - bits {
            place -= 1;
        }
        while place > 0 && cost(place) > self.left {
            place -= 1;
        }
        self.left -= cost(place);
        place
    }

    fn angle(&mut self, whole: &Whole) -> (Halves, i32) {
        let before = self.range.used_eighths();
        let halves = whole.read(self.range, self.left);
        let used = self.range.used_eighths() - before;
        self.left -= used;
        (halves, whole.bits - used)
    }

    /// Reads the shape of one channel in the blocks it has by now.
    fn part(&mut self, mut part: Part, shape: &mut [f32], source: Option<&[f32]>) -> u32 {
        let costs = costs(shape.len());
        let most = costs.last().map_or(0, |cost| i32::from(*cost));
        if part.size >= 0 && part.bits > most + 12 && shape.len() > 2 {
            return self.halves(part, shape, source);
        }
        let place = self.afford(costs, part.bits);
        if place > 0 {
            let how = [part.blocks, self.spread];
            return read_shape(self.range, shape, pulses(place), how, part.gain);
        }
        let all = (1 << part.blocks) - 1;
        part.filled &= all;
        if part.filled == 0 {
            shape.fill(0.0);
            return 0;
        }
        let sounding = if let Some(source) = source {
            for (x, source) in zip(&mut *shape, source) {
                let is_up = next(&mut self.seed) & 0x8000 != 0;
                *x = source + if is_up { 1.0 / 256.0 } else { -1.0 / 256.0 };
            }
            part.filled
        } else {
            for x in &mut *shape {
                *x = noise(&mut self.seed);
            }
            all
        };
        scale_to(shape, part.gain);
        sounding
    }

    fn halves(&mut self, mut part: Part, shape: &mut [f32], source: Option<&[f32]>) -> u32 {
        let half = shape.len() / 2;
        let before = part.blocks;
        part.size -= 1;
        if before == 1 {
            part.filled = part.filled & 1 | part.filled << 1;
        }
        part.blocks = before.div_ceil(2);
        let whole = Whole {
            band: part.band,
            size: part.size,
            len: int(half),
            bits: part.bits,
            kind: if before > 1 { Kind::Blocks } else { Kind::Even },
        };
        let (mut halves, bits) = self.angle(&whole);
        if before > 1 {
            halves.favour_quiet(&whole);
        }
        let (first, second) = shape.split_at_mut(half);
        let sources = source.map(|source| source.split_at(half));
        let mut run = |reader: &mut Self, side: usize, bits: i32| {
            if !halves.sounding()[side] {
                part.filled &= !(((1 << part.blocks) - 1) << (side * part.blocks));
            }
            let part = Part {
                bits,
                filled: part.filled >> (side * part.blocks),
                gain: part.gain * halves.gains[side],
                ..part
            };
            if side == 0 {
                reader.part(part, first, sources.map(|both| both.0))
            } else {
                reader.part(part, second, sources.map(|both| both.1)) << (before / 2)
            }
        };
        let bits = halves.share(bits);
        let early = usize::from(bits[0] < bits[1]);
        let late = 1 - early;
        let left = self.left;
        let sounding = run(self, early, bits[early]);
        let more = halves.carry(bits[early], left - self.left, late);
        sounding | run(self, late, bits[late] + more)
    }

    /// A band of one amplitude: only its sign.
    fn sign(&mut self, shape: &mut [f32]) -> u32 {
        let mut is_down = false;
        if self.left >= BIT {
            is_down = self.range.plain(1) == 1;
            self.left -= BIT;
        }
        shape[0] = if is_down { -1.0 } else { 1.0 };
        1
    }

    /// Reads the shape of one channel. `source` is what a band without bits takes over.
    pub(super) fn one(
        &mut self,
        part: Part,
        change: i32,
        shape: &mut [f32],
        source: Option<&[f32]>,
    ) -> u32 {
        if shape.len() == 1 {
            return self.sign(shape);
        }
        let change = Change::new(change, part.blocks, shape.len());
        let mut copy = [0.0; WIDEST];
        let source = source.map(|source| {
            let copy = &mut copy[..source.len()];
            copy.copy_from_slice(source);
            change.apply(copy);
            &*copy
        });
        let part = Part {
            blocks: change.blocks,
            filled: change.apply_to(part.filled),
            ..part
        };
        let sounding = self.part(part, shape, source);
        change.undo(shape);
        change.undo_to(sounding)
    }

    /// Reads what both channels share and what they differ in. `kept` gets the shared part.
    pub(super) fn both(
        &mut self,
        part: Part,
        (change, is_joined): (i32, bool),
        [left, right]: [&mut [f32]; 2],
        source: Option<&[f32]>,
        kept: &mut [f32],
    ) -> u32 {
        if left.len() == 1 {
            self.sign(left);
            self.sign(right);
            kept[0] = left[0];
            return 1;
        }
        let whole = Whole {
            band: part.band,
            size: part.size,
            len: int(left.len()),
            bits: part.bits,
            kind: if is_joined {
                Kind::Joined
            } else {
                Kind::Channels
            },
        };
        let (halves, bits) = self.angle(&whole);
        let part = Part { bits, ..part };
        let shapes = [&mut *left, &mut *right];
        let sounding = if whole.len == 2 {
            self.pair(part, change, &halves, shapes, source, kept)
        } else {
            self.middle_and_side(part, change, &halves, shapes, source, kept)
        };
        if halves.is_turned {
            for x in right {
                *x = -*x;
            }
        }
        sounding
    }

    /// Reads two amplitudes of both channels. The side stands at a right angle to the middle, so
    /// only its sign is read.
    fn pair(
        &mut self,
        mut part: Part,
        change: i32,
        halves: &Halves,
        [left, right]: [&mut [f32]; 2],
        source: Option<&[f32]>,
        kept: &mut [f32],
    ) -> u32 {
        let mut sign = 1.0;
        if halves.sounding() == [true; 2] {
            part.bits -= BIT;
            self.left -= BIT;
            if self.range.plain(1) == 1 {
                sign = -1.0;
            }
        }
        let (loud, quiet) = if halves.is_second_louder() {
            (&mut *right, &mut *left)
        } else {
            (&mut *left, &mut *right)
        };
        let sounding = self.one(part, change, loud, source);
        keep(kept, loud);
        (quiet[0], quiet[1]) = (-sign * loud[1], sign * loud[0]);
        let [middle, side] = halves.gains;
        for (a, b) in zip(left, right) {
            let (x, y) = (*a * middle, *b * side);
            (*a, *b) = (x - y, x + y);
        }
        sounding
    }

    fn middle_and_side(
        &mut self,
        part: Part,
        change: i32,
        halves: &Halves,
        [left, right]: [&mut [f32]; 2],
        source: Option<&[f32]>,
        kept: &mut [f32],
    ) -> u32 {
        let [middle, side] = halves.gains;
        let mut first = part;
        if !halves.sounding()[0] {
            first.filled = 0;
        }
        let mut second = Part {
            filled: 0,
            gain: side,
            ..part
        };
        [first.bits, second.bits] = halves.share(part.bits);
        let before = self.left;
        let mut sounding;
        if first.bits >= second.bits {
            sounding = self.one(first, change, left, source);
            second.bits += halves.carry(first.bits, before - self.left, 1);
            sounding |= self.one(second, change, right, None);
        } else {
            sounding = self.one(second, change, right, None);
            first.bits += halves.carry(second.bits, before - self.left, 0);
            sounding |= self.one(first, change, left, source);
        }
        keep(kept, left);
        merge(left, right, middle);
        sounding
    }
}

/// Keeps a shape for higher bands, as loud as noise.
pub(super) fn keep(kept: &mut [f32], shape: &[f32]) {
    #[allow(clippy::cast_precision_loss)]
    let scale = sqrt(shape.len() as f32);
    for (kept, x) in zip(kept, shape) {
        *kept = x * scale;
    }
}

/// Goes from the middle and the side to both channels, each scaled again.
fn merge(left: &mut [f32], right: &mut [f32], middle: f32) {
    let both: f32 = zip(&*left, &*right).map(|(x, y)| x * y).sum();
    let side: f32 = right.iter().map(|y| y * y).sum();
    let powers = [-2.0, 2.0].map(|x| middle * middle + side + x * middle * both);
    if powers.iter().any(|power| *power < 6e-4) {
        right.copy_from_slice(left);
        return;
    }
    let [left_scale, right_scale] = powers.map(|power| 1.0 / sqrt(power));
    for (a, b) in zip(left, right) {
        let (x, y) = (*a * middle, *b);
        (*a, *b) = ((x - y) * left_scale, (x + y) * right_scale);
    }
}
