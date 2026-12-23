//! The loudness of each band, a power of two: a coarse step from what the frame before had, then
//! finer ones as the bits allow.

use super::Frame;
use super::allocation::{Allocation, MOST_FINE};
use super::tables::{BANDS, CHANGES};
use crate::opus::range::Range;

/// The loudness of the bands of both channels.
pub(super) type Loudness = [[f32; BANDS]; 2];

/// How much of the loudness before is kept, by the length of the frame.
const KEPT: [f32; 4] = [0.898_437_5, 0.796_875, 0.648_437_5, 0.5];

/// How much of a change the next band does not follow, by the length of the frame.
const HELD: [f32; 4] = [0.920_013_4, 0.680_053_7, 0.369_995_12, 0.200_012_2];

/// The same in a frame that stands alone.
const HELD_ALONE: f32 = 0.149_993_9;

/// A change of loudness, rarer the larger it is. `none` is how often there is none, of 32768.
fn change(range: &mut Range<'_>, none: u32, decay: u32) -> i32 {
    range.find(1 << 15, |place| {
        if place < none {
            return (0, none, 0);
        }
        let mut low = none;
        let mut share = (((32768 - 32 - none) * (16384 - decay)) >> 15) + 1;
        let mut size = 1;
        while share > 1 && place >= low + 2 * share {
            low += 2 * share;
            share = (((2 * share - 2) * decay) >> 15) + 1;
            size += 1;
        }
        if share == 1 {
            let more = (place - low) / 2;
            size += more.cast_signed();
            low += more * 2;
        }
        // down comes before up
        if place < low + share {
            (low, (low + share).min(1 << 15), -size)
        } else {
            (low + share, (low + 2 * share).min(1 << 15), size)
        }
    })
}

/// As [`change`], in what the bits left allow.
fn any_change(range: &mut Range<'_>, [none, decay]: [u8; 2]) -> i32 {
    match range.size() - range.used() {
        15.. => change(range, u32::from(none) << 7, u32::from(decay) << 6),
        2..15 => [0, -1, 1][range.symbol(&[2, 1, 1])],
        1 => -i32::from(range.rare(1)),
        _ => -1,
    }
}

#[allow(clippy::cast_precision_loss)]
fn float(x: i32) -> f32 {
    x as f32
}

/// Reads the coarse steps.
pub(super) fn read_coarse(
    range: &mut Range<'_>,
    frame: &Frame,
    alone: bool,
    loudness: &mut Loudness,
) {
    let (kept, held) = if alone {
        (0.0, HELD_ALONE)
    } else {
        (KEPT[frame.size], HELD[frame.size])
    };
    let changes = &CHANGES[frame.size][usize::from(alone)];
    let mut before = [0.0; 2];
    for band in frame.start..frame.end {
        for (loudness, before) in loudness.iter_mut().zip(&mut before).take(frame.channels) {
            let change = float(any_change(range, changes[band]));
            loudness[band] = loudness[band].max(-9.0) * kept + *before + change;
            *before += change - held * change;
        }
    }
}

/// Reads the finer steps.
pub(super) fn read_fine(
    range: &mut Range<'_>,
    frame: &Frame,
    allocation: &Allocation,
    loudness: &mut Loudness,
) {
    for band in frame.start..frame.end {
        let bits = allocation.fine[band];
        if bits == 0 {
            continue;
        }
        for loudness in loudness.iter_mut().take(frame.channels) {
            let step = float(range.plain(bits).cast_signed());
            loudness[band] += (step + 0.5) / float(1 << bits) - 0.5;
        }
    }
}

/// Spends the bits left at the end of the frame, one more for each band that can use it.
pub(super) fn read_rest(
    range: &mut Range<'_>,
    frame: &Frame,
    allocation: &Allocation,
    loudness: &mut Loudness,
) {
    let mut left = (range.size() - range.used()).max(0).unsigned_abs() as usize;
    for late in [false, true] {
        for band in frame.start..frame.end {
            let bits = allocation.fine[band];
            if bits >= MOST_FINE || allocation.late[band] != late {
                continue;
            }
            if left < frame.channels {
                return;
            }
            left -= frame.channels;
            for loudness in loudness.iter_mut().take(frame.channels) {
                let up = range.plain(1) == 1;
                let step = 0.25 / float(1 << bits);
                loudness[band] += if up { step } else { -step };
            }
        }
    }
}
