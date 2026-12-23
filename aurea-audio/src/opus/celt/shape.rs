//! The shape of a band, as pulses in a few places, scaled so that its squares add up to one.

use aurea_math::{cos, sqrt};
use core::f32::consts::FRAC_PI_2;

use crate::opus::range::Range;

/// The most pulses, and one more for none.
const PULSES: usize = 129;

/// How many ways there are to put up to so many pulses in `size` places, with signs.
struct Ways([u32; PULSES]);

impl Ways {
    fn new(size: usize, pulses: usize) -> Self {
        let mut ways = [2_u32; PULSES];
        ways[0] = 1;
        for _ in 1..size {
            let mut before = 1_u32;
            for k in 1..=pulses {
                let old = ways[k];
                ways[k] = old.wrapping_add(ways[k - 1]).wrapping_add(before);
                before = old;
            }
        }
        Self(ways)
    }

    /// Goes to one place less.
    fn shorten(&mut self, pulses: usize) {
        let (mut left, mut old_left) = (1_u32, 1_u32);
        for ways in &mut self.0[1..=pulses] {
            let old = *ways;
            left = old.wrapping_sub(old_left).wrapping_sub(left);
            (*ways, old_left) = (left, old);
        }
    }
}

/// Reads `pulses` pulses into `shape`, and gives the sum of their squares.
fn read_pulses(range: &mut Range<'_>, shape: &mut [f32], pulses: usize) -> f32 {
    let mut ways = Ways::new(shape.len(), pulses);
    let mut index = range.even(ways.0[pulses]);
    let mut left = pulses;
    let mut power = 0;
    let len = shape.len();
    for (at, out) in shape.iter_mut().enumerate() {
        if left == 0 {
            *out = 0.0;
            continue;
        }
        let all = ways.0[left];
        if at + 1 < len {
            ways.shorten(left);
        } else {
            // only no pulse fits in no place
            ways.0 = [0; PULSES];
            ways.0[0] = 1;
        }
        // those with a pulse up or none come before those with one down
        let half = u32::midpoint(ways.0[left], all);
        let is_down = index >= half;
        if is_down {
            index -= half;
        }
        let before = left;
        let mut first = half - ways.0[left];
        while first > index {
            left -= 1;
            first -= ways.0[left];
        }
        index -= first;
        let count = u16::try_from(before - left).unwrap_or(0);
        power += u32::from(count) * u32::from(count);
        let count = f32::from(count);
        *out = if is_down { -count } else { count };
    }
    #[allow(clippy::cast_precision_loss)]
    let power = power as f32;
    power
}

/// Turns each pair `stride` apart, up and then down again.
fn turn(shape: &mut [f32], stride: usize, cos: f32, sin: f32) {
    let len = shape.len();
    let mut pair = |at: usize| {
        let (a, b) = (shape[at], shape[at + stride]);
        shape[at + stride] = cos * b + sin * a;
        shape[at] = cos * a - sin * b;
    };
    for at in 0..len - stride {
        pair(at);
    }
    for at in (0..(len - stride).saturating_sub(stride)).rev() {
        pair(at);
    }
}

/// Spreads few pulses out, so that they do not sound like tones. `spread` is 1 to 3, or 0 for not
/// at all.
fn spread_out(shape: &mut [f32], blocks: usize, pulses: usize, spread: usize) {
    let len = shape.len();
    if spread == 0 || 2 * pulses >= len {
        return;
    }
    let factor = [15, 10, 5][spread - 1];
    #[allow(clippy::cast_precision_loss)]
    let gain = len as f32 / (len + factor * pulses) as f32;
    let part = gain * gain / 2.0;
    let (cos, sin) = (cos(FRAC_PI_2 * part), cos(FRAC_PI_2 * (1.0 - part)));
    let mut stride = 0;
    if len >= 8 * blocks {
        // the root of the size of a block, rounded
        stride = 1;
        while (stride * stride + stride) * blocks + (blocks >> 2) < len {
            stride += 1;
        }
    }
    for block in shape.chunks_exact_mut(len / blocks) {
        if stride > 0 {
            turn(block, stride, sin, cos);
        }
        turn(block, 1, cos, sin);
    }
}

/// Reads the shape of a band of `blocks` blocks one after the other, and gives in which of them
/// there is sound.
pub(super) fn read(
    range: &mut Range<'_>,
    shape: &mut [f32],
    pulses: usize,
    [blocks, spread]: [usize; 2],
    gain: f32,
) -> u32 {
    let power = read_pulses(range, shape, pulses);
    let sounding = if blocks == 1 {
        1
    } else {
        let blocks = shape.chunks_exact(shape.len() / blocks).enumerate();
        blocks.fold(0, |sounding, (at, block)| {
            sounding | u32::from(block.iter().any(|x| *x != 0.0)) << at
        })
    };
    let scale = gain / sqrt(power);
    for x in &mut *shape {
        *x *= scale;
    }
    spread_out(shape, blocks, pulses, spread);
    sounding
}

/// Scales a shape so that its squares add up to that of `gain`.
pub(super) fn scale_to(shape: &mut [f32], gain: f32) {
    let power: f32 = shape.iter().map(|x| x * x).sum();
    let scale = gain / sqrt(power + 1e-15);
    for x in shape {
        *x *= scale;
    }
}
