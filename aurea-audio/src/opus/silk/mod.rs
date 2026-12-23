//! The speech half: a voice is made from pulses by two filters, one for its pitch and one for its
//! curve of loud frequencies.

mod channel;
mod curve;
mod frame;
mod pulses;
mod resample;
mod stereo;
mod tables;

use super::range::Range;
use channel::Channel;
use frame::{Frame, Size, Start};
use resample::Resampler;
use stereo::{Line, Stereo, Weights, read_weights};
use tables::FRAMES;

/// What a packet frame has of speech.
#[derive(Clone, Copy)]
pub(super) struct Speech {
    /// The samples of a millisecond: 8, 12 or 16.
    pub(super) rate: usize,
    /// Its length in ms: 10, 20, 40 or 60.
    pub(super) time: usize,
    pub(super) is_stereo: bool,
}

impl Speech {
    fn size(&self) -> Size {
        Size {
            rate: self.rate,
            quarters: if self.time == 10 { 2 } else { 4 },
        }
    }

    /// How many frames of 20 ms it has, or one of 10.
    fn frames(&self) -> usize {
        self.time.div_ceil(20)
    }
}

/// The frames of a channel that are there, by the time they start.
type Present = [bool; 3];

/// The first bits, which say what comes for each channel.
struct Header {
    /// The frames with a voice.
    active: [Present; 2],
    /// The frames of the packet before that are sent again.
    again: [Present; 2],
}

impl Header {
    fn read(range: &mut Range<'_>, speech: Speech) -> Self {
        let channels = 1 + usize::from(speech.is_stereo);
        let frames = speech.frames();
        let mut header = Self {
            active: [[false; 3]; 2],
            again: [[false; 3]; 2],
        };
        let mut has_again = [false; 2];
        for (active, has_again) in header.active.iter_mut().zip(&mut has_again).take(channels) {
            active[..frames].fill_with(|| range.rare(1));
            *has_again = range.rare(1);
        }
        for (again, has_again) in header.again.iter_mut().zip(has_again) {
            if has_again {
                let bits = if frames == 1 {
                    1
                } else {
                    range.symbol(FRAMES[frames - 2])
                };
                *again = [0, 1, 2].map(|at| bits >> at & 1 != 0);
            }
        }
        header
    }
}

/// Reads past the frames that are sent again. They are for packets that were lost.
fn skip_again(range: &mut Range<'_>, speech: Speech, again: &[Present; 2]) {
    let mut periods = [None; 2];
    for at in 0..speech.frames() {
        for (channel, period) in periods.iter_mut().enumerate() {
            if !again[channel][at] {
                continue;
            }
            if channel == 0 && speech.is_stereo {
                read_weights(range);
                if !again[1][at] {
                    range.symbol(&[192, 64]);
                }
            }
            let start = if at > 0 && again[channel][at - 1] {
                Start::After
            } else {
                Start::Alone
            };
            Frame::read(range, speech.size(), true, start, period);
        }
    }
}

pub(super) struct Decoder {
    /// The samples of each channel given.
    channels: usize,
    /// The middle and the side.
    parts: [Channel; 2],
    resamplers: [Resampler; 2],
    stereo: Stereo,
    /// The rate and the channels of the last frame.
    rate: usize,
    is_stereo: bool,
    /// Whether the last frame had no side.
    is_middle: bool,
}

impl Decoder {
    pub(super) const fn new(channels: usize) -> Self {
        Self {
            channels,
            parts: [const { Channel::new() }; 2],
            resamplers: [const { Resampler::new() }; 2],
            stereo: Stereo::new(),
            rate: 0,
            is_stereo: false,
            is_middle: false,
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::new(self.channels);
    }

    /// Makes ready for sound that may differ from the last one.
    fn change(&mut self, speech: Speech) {
        if speech.rate != self.rate {
            self.rate = speech.rate;
            self.parts = [const { Channel::new() }; 2];
            self.resamplers = [const { Resampler::new() }; 2];
        }
        if speech.is_stereo && !self.is_stereo {
            self.parts[1] = Channel::new();
            self.stereo.start_side();
            let [left, right] = &mut self.resamplers;
            right.follow(left);
        }
        self.is_stereo = speech.is_stereo;
    }

    /// Decodes a frame into `out`, at 48 kHz and one sample of each channel in turn.
    pub(super) fn decode(&mut self, range: &mut Range<'_>, speech: Speech, out: &mut [f32]) {
        self.change(speech);
        let header = Header::read(range, speech);
        skip_again(range, speech, &header.again);
        let size = speech.size();
        let mut periods = [None; 2];
        let len = out.len() / speech.frames();
        for (at, out) in out.chunks_exact_mut(len).enumerate() {
            let mut lines = [[0.0; 2 + channel::LONGEST]; 2];
            let mut weights = [0; 2];
            let mut is_middle = !speech.is_stereo;
            if speech.is_stereo {
                weights = read_weights(range);
                is_middle = !header.active[1][at] && range.symbol(&[192, 64]) == 1;
                if !is_middle && self.is_middle {
                    self.parts[1] = Channel::new();
                }
            }
            for (part, line) in lines.iter_mut().enumerate() {
                if part == 1 && is_middle {
                    break;
                }
                let start = if at == 0 {
                    Start::Alone
                } else if part == 1 && self.is_middle {
                    Start::AfterNone
                } else {
                    Start::After
                };
                let is_active = header.active[part][at];
                let frame = Frame::read(range, size, is_active, start, &mut periods[part]);
                let samples = self.parts[part].decode(&frame, size);
                line[2..][..samples.len()].copy_from_slice(samples);
            }
            self.is_middle = speech.is_stereo && is_middle;
            self.give(&mut lines, weights, size, out);
        }
    }

    /// Goes on with what was there in place of a frame that is lost.
    pub(super) fn conceal(&mut self, speech: Speech, out: &mut [f32]) {
        let speech = Speech {
            rate: if self.rate == 0 {
                speech.rate
            } else {
                self.rate
            },
            is_stereo: self.is_stereo,
            ..speech
        };
        self.change(speech);
        let size = speech.size();
        let len = out.len() / speech.frames();
        for out in out.chunks_exact_mut(len) {
            let mut lines = [[0.0; 2 + channel::LONGEST]; 2];
            let has_side = speech.is_stereo && !self.is_middle;
            for (part, line) in lines.iter_mut().enumerate().take(1 + usize::from(has_side)) {
                let samples = self.parts[part].conceal(size);
                line[2..][..samples.len()].copy_from_slice(samples);
            }
            let weights = self.stereo.weights();
            self.give(&mut lines, weights, size, out);
        }
    }

    /// Gives a frame of both parts at 48 kHz.
    fn give(&mut self, lines: &mut [Line; 2], weights: Weights, size: Size, out: &mut [f32]) {
        let len = size.len();
        let [left, right] = lines;
        let has_both = self.is_stereo && self.channels == 2;
        if has_both {
            self.stereo.split([left, right], weights, size.rate, len);
        } else {
            self.stereo.go_on(left, len);
        }
        let [first, second] = &mut self.resamplers;
        first.run(&left[1..][..len], size.rate, out, self.channels);
        if has_both {
            second.run(&right[1..][..len], size.rate, &mut out[1..], 2);
        } else if self.channels == 2 {
            second.follow(first);
            for [left, right] in out.as_chunks_mut::<2>().0 {
                *right = *left;
            }
        }
    }
}
