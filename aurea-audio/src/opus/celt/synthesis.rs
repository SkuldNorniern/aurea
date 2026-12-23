//! From amplitudes to samples: the inverse transform, the filter that brings back the pitch, and
//! the high frequencies turned down again.

use alloc::boxed::Box;
use alloc::vec;
use core::array::from_fn;
use core::f64::consts::FRAC_PI_2;

use aurea_math::double::sin;

use super::LEAST;
use crate::mdct::Mdct;

/// The filter reaches so far back.
const REACH: usize = 1026;

/// The longest frame.
const LONGEST: usize = LEAST << 3;

/// Brings back the pitch by adding what was one period ago.
#[derive(Clone, Copy)]
pub(super) struct Pitch {
    pub(super) period: usize,
    pub(super) gain: f32,
    pub(super) kind: usize,
}

impl Pitch {
    pub(super) const NONE: Self = Self {
        period: 15,
        gain: 0.0,
        kind: 0,
    };

    /// How much of the samples around one period ago to add, from the middle out.
    fn taps(&self) -> [f32; 3] {
        const KINDS: [[f32; 3]; 3] = [
            [0.306_640_62, 0.217_041_02, 0.129_638_67],
            [0.463_867_2, 0.268_066_4, 0.0],
            [0.799_804_7, 0.100_097_656, 0.0],
        ];
        KINDS[self.kind].map(|tap| tap * self.gain)
    }
}

/// The rising half of the window, for the samples two blocks share.
pub(in crate::opus) type Window = [f32; LEAST];

pub(in crate::opus) fn window() -> Window {
    from_fn(|at| {
        #[allow(clippy::cast_precision_loss)]
        let part = (at as f64 + 0.5) / LEAST as f64;
        let rise = sin(FRAC_PI_2 * part);
        #[allow(clippy::cast_possible_truncation)]
        let value = sin(FRAC_PI_2 * rise * rise) as f32;
        value
    })
}

/// What a channel keeps from frame to frame.
struct Channel {
    /// The samples before the frame, and those of the frame.
    samples: Box<[f32]>,
    /// The end of the last block, to be added to the next.
    tail: Window,
    /// The last sample, with the high frequencies turned down.
    last: f32,
}

impl Channel {
    fn new() -> Self {
        Self {
            samples: vec![0.0; REACH + LONGEST].into(),
            tail: [0.0; LEAST],
            last: 0.0,
        }
    }

    /// Adds `filter` to the samples from `start` to `end`, fading over from `before`.
    fn filter(&mut self, window: &Window, [start, end]: [usize; 2], [before, filter]: [Pitch; 2]) {
        if before.gain == 0.0 && filter.gain == 0.0 {
            return;
        }
        let samples = &mut self.samples[..REACH + end];
        let around = |samples: &[f32], at: usize, period: usize, taps: [f32; 3]| {
            let near = &samples[at - period - 2..][..5];
            near[2] * taps[0] + (near[1] + near[3]) * taps[1] + (near[0] + near[4]) * taps[2]
        };
        let (old_taps, taps) = (before.taps(), filter.taps());
        for (at, window) in (REACH + start..).zip(window) {
            let part = window * window;
            let old = around(samples, at, before.period, old_taps);
            let new = around(samples, at, filter.period, taps);
            samples[at] += old * (1.0 - part) + new * part;
        }
        if filter.gain == 0.0 {
            return;
        }
        for at in REACH + start + LEAST..samples.len() {
            samples[at] += around(samples, at, filter.period, taps);
        }
    }
}

pub(super) struct Synthesis {
    window: Window,
    transforms: [Mdct; 4],
    channels: Box<[Channel]>,
    /// The filter of the last frame, and the one its last block had.
    pitches: [Pitch; 2],
}

impl Synthesis {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            window: window(),
            transforms: from_fn(|size| Mdct::new(LEAST << size)),
            channels: (0..channels).map(|_| Channel::new()).collect(),
            pitches: [Pitch::NONE; 2],
        }
    }

    pub(super) fn reset(&mut self) {
        self.channels.fill_with(Channel::new);
        self.pitches = [Pitch::NONE; 2];
    }

    /// Goes on with the samples of a channel. The `amplitudes` of `blocks` blocks take turns.
    pub(super) fn transform(&mut self, channel: usize, amplitudes: &[f32], blocks: usize) {
        const HALF: usize = LEAST / 2;
        let Channel { samples, tail, .. } = &mut self.channels[channel];
        let len = amplitudes.len() / blocks;
        let transform = &mut self.transforms[(len / LEAST).trailing_zeros() as usize];
        let mut block = [0.0; LONGEST];
        let block = &mut block[..len];
        for (at, out) in samples[REACH..][..amplitudes.len()]
            .chunks_exact_mut(len)
            .enumerate()
        {
            for (x, amplitude) in block
                .iter_mut()
                .zip(amplitudes[at..].iter().step_by(blocks))
            {
                *x = *amplitude;
            }
            transform.run(block, 1.0);
            // the block starts and ends within what it shares with its neighbours, and is mirrored
            // there
            for (out, x) in out[HALF..].iter_mut().zip(block.iter().rev()) {
                *out = -x;
            }
            for (at, x) in block[len - HALF..].iter().enumerate() {
                out[at] = *x * self.window[at] + tail[at];
                let at = LEAST - 1 - at;
                out[at] = out[at] * self.window[at] + tail[at];
            }
            for (at, x) in block[..HALF].iter().enumerate() {
                tail[HALF + at] = -x * self.window[HALF - 1 - at];
                tail[HALF - 1 - at] = -x * self.window[HALF + at];
            }
        }
    }

    /// Brings back the pitch in a frame of `len` samples that ends with `pitch`.
    pub(super) fn filter(&mut self, len: usize, pitch: Pitch) {
        let [last, before] = self.pitches;
        for channel in &mut self.channels {
            channel.filter(&self.window, [0, LEAST], [before, last]);
            if len > LEAST {
                channel.filter(&self.window, [LEAST, len], [last, pitch]);
            }
        }
        self.pitches = [pitch, if len > LEAST { pitch } else { last }];
    }

    /// Gives the frame, one sample of each channel in turn.
    pub(super) fn finish(&mut self, out: &mut [f32]) {
        const FALL: f32 = 0.850_006_1;
        let count = self.channels.len();
        let len = out.len() / count;
        for (at, channel) in self.channels.iter_mut().enumerate() {
            let samples = &channel.samples[REACH..][..len];
            for (out, sample) in out[at..].iter_mut().step_by(count).zip(samples) {
                channel.last = sample + channel.last * FALL;
                *out = channel.last / 32768.0;
            }
            channel.samples.copy_within(len..len + REACH, 0);
        }
    }
}
