//! Where the samples of a voice come from, part by part.

use std::sync::Arc;
use std::task::Waker;
use std::time::Duration;

use aurea_media::stream::MediaSource;

use super::convert::Converter;
use super::file::{File, Input};
use super::packets::Packets;
use super::{Error, Frame};

/// What a sound is made of.
#[derive(Clone)]
pub(super) enum Origin {
    /// A file, and how many of its tracks of sound come before the one that plays.
    File(Input, usize),
    Samples {
        samples: Arc<[f32]>,
        rate: u32,
        channels: u8,
    },
    Stream(MediaSource),
}

impl Origin {
    pub(super) fn open(&self) -> Result<Feed, Error> {
        Ok(match self {
            Self::File(input, track) => Feed::File(Box::new(File::open(input, *track)?)),
            Self::Samples {
                samples,
                rate,
                channels,
            } => Feed::Samples(Samples {
                converter: Converter::new(*rate, *channels)?,
                samples: Arc::clone(samples),
                rate: *rate,
                channels: (*channels).into(),
                at: 0,
            }),
            Self::Stream(source) => Feed::Packets(Box::new(Packets::new(source))),
        })
    }
}

/// What [`Feed::next`] has.
pub(super) enum Part {
    More,
    /// More, which starts at this time and not where the last part ended.
    Jump(Duration),
    /// It has not come yet.
    Waiting,
    /// There are no more. Then either [`Feed::rewind`] or [`Feed::finish`] follows.
    Over,
}

pub(super) enum Feed {
    File(Box<File>),
    Samples(Samples),
    Packets(Box<Packets>),
}

impl Feed {
    /// Adds the next part to `out`. When it has not come yet, `waker` is woken once it may have.
    pub(super) fn next(&mut self, waker: &Waker, out: &mut Vec<Frame>) -> Result<Part, Error> {
        let has_more = match self {
            Self::File(file) => file.next(out)?,
            Self::Samples(samples) => samples.next(out),
            Self::Packets(packets) => return packets.next(waker, out),
        };
        Ok(if has_more { Part::More } else { Part::Over })
    }

    /// Adds what is still to come of the last parts.
    pub(super) fn finish(&mut self, out: &mut Vec<Frame>) {
        if let Some(converter) = self.converter() {
            converter.finish(out);
        }
    }

    /// Starts over, as if the start followed the end.
    pub(super) fn rewind(&mut self) -> Result<(), Error> {
        self.go(Duration::ZERO)
    }

    pub(super) fn seek(&mut self, time: Duration) -> Result<(), Error> {
        if let Some(converter) = self.converter() {
            converter.reset();
        }
        self.go(time)
    }

    /// None before the first packet of a stream.
    fn converter(&mut self) -> Option<&mut Converter> {
        match self {
            Self::File(file) => Some(file.converter()),
            Self::Samples(samples) => Some(&mut samples.converter),
            Self::Packets(packets) => packets.converter(),
        }
    }

    fn go(&mut self, time: Duration) -> Result<(), Error> {
        match self {
            Self::File(file) => file.go(time)?,
            Self::Samples(samples) => samples.go(time),
            Self::Packets(packets) => packets.go(time),
        }
        Ok(())
    }

    pub(super) fn duration(&self) -> Option<Duration> {
        match self {
            Self::File(file) => file.duration(),
            Self::Packets(packets) => packets.duration(),
            Self::Samples(samples) => {
                let count = (samples.samples.len() / samples.channels) as f64;
                Some(Duration::from_secs_f64(count / f64::from(samples.rate)))
            }
        }
    }
}

/// The sample of each channel at `time`.
pub(super) fn frame_at(time: Duration, rate: u32) -> u64 {
    let nanos = time.as_nanos() * u128::from(rate);
    u64::try_from((nanos + 500_000_000) / 1_000_000_000).unwrap_or(u64::MAX)
}

/// Samples in memory.
pub(super) struct Samples {
    converter: Converter,
    samples: Arc<[f32]>,
    rate: u32,
    channels: usize,
    at: usize,
}

impl Samples {
    fn next(&mut self, out: &mut Vec<Frame>) -> bool {
        let rest = &self.samples[self.at..];
        let part = &rest[..rest.len().min(1024 * self.channels)];
        if part.is_empty() {
            return false;
        }
        self.at += part.len();
        self.converter.push(part, out);
        true
    }

    fn go(&mut self, time: Duration) {
        let frame = usize::try_from(frame_at(time, self.rate)).unwrap_or(usize::MAX);
        let at = frame.saturating_mul(self.channels);
        self.at = at.min(self.samples.len());
    }
}
