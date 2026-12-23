//! From what a frame says to the samples of a channel: one filter brings back the pitch, and one
//! the curve.

use super::curve::{Curve, Filter, LINES};
use super::frame::{Frame, Loud, Pitch, Size};

/// The most samples of a frame.
pub(super) const LONGEST: usize = 320;

/// The samples kept from before. The filters reach back 306: the longest period, what its filter
/// takes around, and the lines.
const REACH: usize = LONGEST;

/// Samples of a frame, after some of those before.
type Line = [f32; REACH + LONGEST];

/// What a channel keeps from frame to frame.
pub(super) struct Channel {
    /// The samples given.
    given: Line,
    /// Those before they were cut off at the loudest.
    whole: [f32; LINES],
    curve: Option<Curve>,
    /// How loud the last quarter was.
    loud: i32,
    /// What brought back the last frame, for one that is lost.
    last: Last,
}

/// How to go on after a frame.
#[derive(Clone, Copy)]
struct Last {
    filter: Filter,
    /// The pitch, or none.
    period: Option<usize>,
    /// How much is kept, less with each frame that is lost.
    kept: f32,
}

/// Makes the gain of a step of loudness.
fn gain(loud: i32) -> f32 {
    let log = ((0x001D_1C71 * i64::from(loud)) >> 16) + 2090;
    let (whole, part) = (1 << (log >> 7), log & 127);
    let gain = whole + (((-174 * part * (128 - part)) >> 16) + part) * (whole >> 7);
    #[allow(clippy::cast_precision_loss)]
    let gain = gain as f32 / 65536.0;
    gain
}

/// What the filter gives for the sample at `at`.
#[inline(always)]
fn predict(samples: &[f32], at: usize, filter: &Filter) -> f32 {
    let mut sum = 0.0;
    for (x, tap) in samples[at - LINES..at].iter().rev().zip(filter) {
        sum += x * tap;
    }
    sum
}

impl Channel {
    pub(super) const fn new() -> Self {
        Self {
            given: [0.0; REACH + LONGEST],
            whole: [0.0; LINES],
            curve: None,
            loud: 10,
            last: Last {
                filter: [0.0; LINES],
                period: None,
                kept: 1.0,
            },
        }
    }

    fn louder(&mut self, loud: Loud) -> f32 {
        self.loud = match loud {
            Loud::At(loud) => loud.max(self.loud - 16),
            Loud::By(step) => (self.loud + step - 4).max(2 * step - 16).clamp(0, 63),
        };
        gain(self.loud)
    }

    /// Makes the samples of a frame, and gives them.
    pub(super) fn decode(&mut self, frame: &Frame, size: Size) -> &[f32] {
        let filter = frame.curve.filter();
        let mut early = filter;
        let mut is_blended = false;
        if let Some(before) = &self.curve
            && frame.blend < 4
        {
            early = frame.curve.between(before, frame.blend).filter();
            is_blended = true;
        }
        self.curve = Some(frame.curve);
        let quarter = size.quarter();
        let mut whole = [0.0; LINES + LONGEST];
        whole[..LINES].copy_from_slice(&self.whole);
        // the samples before the filter of the curve
        let mut plain = [0.0; REACH + LONGEST];
        for at in 0..size.quarters {
            let loud = self.louder(frame.loud[at]);
            let filter = if at < 2 { &early } else { &filter };
            let start = at * quarter;
            let fed = &frame.samples[start..][..quarter];
            #[allow(clippy::cast_precision_loss)]
            for (plain, x) in plain[REACH + start..].iter_mut().zip(fed) {
                *plain = *x as f32 / 8_388_608.0 * loud;
            }
            if let Some(pitch) = &frame.pitch {
                if at == 0 || at == 2 && is_blended {
                    let kept = if at == 0 { pitch.kept } else { 1.0 };
                    self.flatten(&mut plain, REACH + start, filter, kept);
                }
                let (period, taps) = (pitch.periods[at], &pitch.filters[at]);
                for at in REACH + start..REACH + start + quarter {
                    let around = &plain[at - period - 2..][..5];
                    let sum: f32 = around.iter().rev().zip(taps).map(|(x, tap)| x * tap).sum();
                    plain[at] += sum;
                }
            }
            for at in start..start + quarter {
                let sample = plain[REACH + at] + predict(&whole, LINES + at, filter);
                whole[LINES + at] = sample;
                self.given[REACH + at] = sample.clamp(-1.0, 1.0);
            }
        }
        self.whole.copy_from_slice(&whole[size.len()..][..LINES]);
        let last = |pitch: &Pitch| pitch.periods[size.quarters - 1];
        self.last = Last {
            filter,
            period: frame.pitch.as_ref().map(last),
            kept: 1.0,
        };
        self.finish(size)
    }

    /// Goes on with what the last frames had, quieter each time, in place of a frame that is lost.
    pub(super) fn conceal(&mut self, size: Size) -> &[f32] {
        let Last {
            filter,
            period,
            kept,
        } = self.last;
        let mut plain = [0.0; REACH + LONGEST];
        self.flatten(&mut plain, REACH, &filter, 1.0);
        let mut whole = [0.0; LINES + LONGEST];
        whole[..LINES].copy_from_slice(&self.whole);
        // without a pitch what is taken over should not sound like one
        let (period, fall) = period.map_or((size.rate * 18, 0.8), |period| (period, 0.95));
        let kept = kept * fall;
        for at in 0..size.len() {
            plain[REACH + at] = plain[REACH + at - period] * kept;
            let sample = plain[REACH + at] + predict(&whole, LINES + at, &filter);
            whole[LINES + at] = sample;
            self.given[REACH + at] = sample.clamp(-1.0, 1.0);
        }
        self.whole.copy_from_slice(&whole[size.len()..][..LINES]);
        self.last.kept = kept * fall;
        self.loud = 10;
        self.finish(size)
    }

    /// Undoes the filter for the samples a period can reach before `end`.
    fn flatten(&self, plain: &mut Line, end: usize, filter: &Filter, kept: f32) {
        let start = end - (REACH - LINES);
        for (at, plain) in (start..end).zip(&mut plain[start..end]) {
            let left = self.given[at] - predict(&self.given, at, filter);
            *plain = left.clamp(-1.0, 1.0) * kept;
        }
    }

    /// Moves on to the next frame, and gives the samples of this one.
    fn finish(&mut self, size: Size) -> &[f32] {
        let len = size.len();
        self.given.copy_within(len.., 0);
        // now they end where the next frame starts
        &self.given[REACH - len..REACH]
    }
}
