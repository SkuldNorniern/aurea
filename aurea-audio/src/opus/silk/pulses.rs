//! What the filters are fed: a few pulses in blocks of sixteen, on noise both sides agree on.

use super::frame::Sound;
use super::tables::{DENSE, DOWN, HALF_OF_2, HALF_OF_4, HALF_OF_8, HALF_OF_16, PULSES};
use crate::opus::range::Range;

/// The samples of a block.
const BLOCK: usize = 16;

/// The most blocks: 20 ms at 16 kHz.
const BLOCKS: usize = 20;

/// The samples of a frame.
pub(super) type Pulses = [i32; BLOCK * BLOCKS];

/// Reads how many pulses a block has, and how many lower bits each of its samples.
fn read_count(range: &mut Range<'_>, dense: usize) -> (usize, u32) {
    let mut lower = 0;
    let mut count = range.symbol(&PULSES[dense]);
    while count == 17 {
        lower += 1;
        count = range.symbol(&PULSES[if lower < 10 { 9 } else { 10 }]);
    }
    (count, lower)
}

/// Spreads `count` pulses over the samples, half by half.
fn read_places(range: &mut Range<'_>, samples: &mut [i32], count: usize) {
    if count == 0 {
        return;
    }
    let halves = match samples.len() {
        16 => &HALF_OF_16,
        8 => &HALF_OF_8,
        4 => &HALF_OF_4,
        2 => &HALF_OF_2,
        _ => {
            samples[0] = i32::try_from(count).unwrap_or(0);
            return;
        }
    };
    let first = range.symbol(halves[count - 1]);
    let (left, right) = samples.split_at_mut(samples.len() / 2);
    read_places(range, left, first);
    read_places(range, right, count - first);
}

/// Reads the pulses of `len` samples.
pub(super) fn read(range: &mut Range<'_>, sound: Sound, is_high: bool, len: usize) -> Pulses {
    let mut pulses = [0; BLOCK * BLOCKS];
    let blocks = len.div_ceil(BLOCK);
    let dense = range.symbol(&DENSE[usize::from(sound == Sound::Voiced)]);
    let mut counts = [(0, 0); BLOCKS];
    for count in &mut counts[..blocks] {
        *count = read_count(range, dense);
    }
    for (block, (count, _)) in pulses.as_chunks_mut::<BLOCK>().0.iter_mut().zip(counts) {
        read_places(range, block, count);
    }
    for (block, (_, lower)) in pulses.as_chunks_mut::<BLOCK>().0.iter_mut().zip(counts) {
        if lower == 0 {
            continue;
        }
        for sample in block {
            for _ in 0..lower {
                *sample = *sample << 1 | i32::from(range.symbol(&[136, 120]) == 1);
            }
        }
    }
    for (block, (count, _)) in pulses.as_chunks_mut::<BLOCK>().0.iter_mut().zip(counts) {
        let down = DOWN[sound as usize][usize::from(is_high)][count.min(6)];
        for sample in block {
            if *sample != 0 && range.symbol(&[down, 255 - down + 1]) == 0 {
                *sample = -*sample;
            }
        }
    }
    pulses
}

/// Gives each sample from its pulses, on noise from `seed`. One is 2 to the 23rd.
pub(super) fn add_noise(pulses: &mut [i32], offset: i32, mut seed: u32) {
    for sample in pulses {
        let raw = *sample;
        let value = (raw << 8) - raw.signum() * 20 + offset;
        seed = seed.wrapping_mul(196_314_165).wrapping_add(907_633_515);
        *sample = if seed >> 31 == 1 { -value } else { value };
        seed = seed.wrapping_add_signed(raw);
    }
}
