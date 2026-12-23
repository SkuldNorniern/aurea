//! What a frame of one channel says.

use core::array::from_fn;

use super::curve::Curve;
use super::pulses::{Pulses, add_noise, read as read_pulses};
use super::tables::{
    BENDS, BLENDS, CLEAR, CLEARER_FILTERS, CLEAREST_FILTERS, DULL_FILTERS, LONGER, LOUD, LOUDER,
    NARROW_FOUR, NARROW_TWO, PERIOD_RESTS, PERIODS, PITCHES, WIDE_FOUR, WIDE_TWO,
};
use crate::opus::range::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sound {
    /// No speech.
    Quiet,
    /// Speech without a pitch.
    Unvoiced,
    Voiced,
}

/// The size of a frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Size {
    /// The samples of a millisecond: 8, 12 or 16.
    pub(super) rate: usize,
    /// The quarters it has, of 5 ms: 2 or 4.
    pub(super) quarters: usize,
}

impl Size {
    /// The samples of a quarter.
    pub(super) fn quarter(&self) -> usize {
        self.rate * 5
    }

    pub(super) fn len(&self) -> usize {
        self.quarter() * self.quarters
    }
}

/// What a frame builds on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    /// Nothing before.
    Alone,
    /// The frame before had nothing for this channel.
    AfterNone,
    /// The frame before.
    After,
}

/// How loud a quarter is.
#[derive(Clone, Copy)]
pub(super) enum Loud {
    /// On its own, from 0 to 63.
    At(i32),
    /// From the quarter before.
    By(i32),
}

/// The pitch of a voiced frame, by quarters.
pub(super) struct Pitch {
    /// How many samples ago the sound was the same.
    pub(super) periods: [usize; 4],
    pub(super) filters: [[f32; 5]; 4],
    /// How much is taken over from frames before.
    pub(super) kept: f32,
}

pub(super) struct Frame {
    pub(super) loud: [Loud; 4],
    pub(super) curve: Curve,
    /// How far, in quarters, the first half is from the curve before to this one.
    pub(super) blend: i32,
    pub(super) pitch: Option<Pitch>,
    /// The samples to be filtered. One is 2 to the 23rd.
    pub(super) samples: Pulses,
}

fn number(range: &mut Range<'_>, shares: &[u8]) -> i32 {
    i32::try_from(range.symbol(shares)).unwrap_or(0)
}

/// Reads the period of the frame. `before` is that of the frame before.
fn read_period(range: &mut Range<'_>, size: Size, before: Option<i32>) -> i32 {
    if let Some(before) = before {
        let longer = number(range, &LONGER);
        if longer > 0 {
            return before + longer - 9;
        }
    }
    let rate = i32::try_from(size.rate).unwrap_or(0);
    let high = number(range, &PERIODS);
    let low = number(range, PERIOD_RESTS[size.rate / 4 - 2]);
    high * rate / 2 + low + rate * 2
}

impl Pitch {
    fn read(range: &mut Range<'_>, size: Size, start: Start, before: &mut Option<i32>) -> Self {
        let period = read_period(range, size, *before);
        *before = Some(period);
        let is_narrow = size.rate == 8;
        let is_long = size.quarters == 4;
        let bend = range.symbol(BENDS[usize::from(!is_narrow) * 2 + usize::from(is_long)]);
        let bend: &[i32] = match (is_narrow, is_long) {
            (true, false) => &NARROW_TWO[bend],
            (true, true) => &NARROW_FOUR[bend],
            (false, false) => &WIDE_TWO[bend],
            (false, true) => &WIDE_FOUR[bend],
        };
        let rate = i32::try_from(size.rate).unwrap_or(0);
        let mut periods = [0; 4];
        for (to, bend) in periods.iter_mut().zip(bend) {
            *to = (period + bend).clamp(rate * 2, rate * 18).unsigned_abs() as usize;
        }
        let clear = range.symbol(&CLEAR);
        let mut filters = [[0.0; 5]; 4];
        for filter in &mut filters[..size.quarters] {
            let choice = range.symbol(PITCHES[clear]);
            let taps = match clear {
                0 => DULL_FILTERS[choice],
                1 => CLEARER_FILTERS[choice],
                _ => CLEAREST_FILTERS[choice],
            };
            *filter = taps.map(|tap| f32::from(tap) / 128.0);
        }
        let mut kept = 15565.0;
        if start == Start::Alone {
            kept = [15565.0, 12288.0, 8192.0][range.symbol(&[128, 64, 64])];
        }
        Self {
            periods,
            filters,
            kept: kept / 16384.0,
        }
    }
}

impl Frame {
    /// Reads a frame. `period` is that of the frame before when it was voiced, and becomes that of
    /// this one.
    pub(super) fn read(
        range: &mut Range<'_>,
        size: Size,
        is_active: bool,
        start: Start,
        period: &mut Option<i32>,
    ) -> Self {
        let kind = if is_active {
            2 + range.symbol(&[24, 74, 148, 10])
        } else {
            range.symbol(&[26, 230])
        };
        let sound = [Sound::Quiet, Sound::Unvoiced, Sound::Voiced][kind / 2];
        let is_high = kind % 2 == 1;
        let loud = from_fn(|quarter| {
            if quarter >= size.quarters {
                Loud::By(4)
            } else if quarter == 0 && start != Start::After {
                let high = number(range, &LOUD[sound as usize]);
                Loud::At(high * 8 + number(range, &[32; 8]))
            } else {
                Loud::By(number(range, &LOUDER))
            }
        });
        let curve = Curve::read(range, size.rate == 16, sound == Sound::Voiced);
        let blend = if size.quarters == 4 {
            number(range, &BLENDS)
        } else {
            4
        };
        if start != Start::After || sound != Sound::Voiced {
            *period = None;
        }
        let pitch = (sound == Sound::Voiced).then(|| Pitch::read(range, size, start, period));
        let seed = u32::try_from(range.symbol(&[64; 4])).unwrap_or(0);
        let mut samples = read_pulses(range, sound, is_high, size.len());
        let offset = match (sound, is_high) {
            (Sound::Voiced, false) => 8,
            (Sound::Voiced, true) | (_, false) => 25,
            (_, true) => 60,
        };
        add_noise(&mut samples[..size.len()], offset, seed);
        Self {
            loud,
            curve,
            blend,
            pitch,
            samples,
        }
    }
}
