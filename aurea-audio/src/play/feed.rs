//! Where the samples of a voice come from, part by part.

use std::sync::Arc;
use std::time::Duration;

use super::convert::Converter;
use super::file::{File, Input};
use super::{Error, Frame};

/// What a sound is made of.
#[derive(Clone)]
pub(super) enum Origin {
    File(Input),
    Samples {
        samples: Arc<[f32]>,
        rate: u32,
        channels: u8,
    },
}

impl Origin {
    pub(super) fn open(&self) -> Result<Feed, Error> {
        Ok(match self {
            Self::File(input) => Feed::File(Box::new(File::open(input)?)),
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
        })
    }
}

pub(super) enum Feed {
    File(Box<File>),
    Samples(Samples),
}

impl Feed {
    /// Adds the next part to `out`, or gives `false` after the last. Then either
    /// [`rewind`](Self::rewind) or [`finish`](Self::finish) follows.
    pub(super) fn next(&mut self, out: &mut Vec<Frame>) -> Result<bool, Error> {
        match self {
            Self::File(file) => file.next(out),
            Self::Samples(samples) => Ok(samples.next(out)),
        }
    }

    /// Adds what is still to come of the last parts.
    pub(super) fn finish(&mut self, out: &mut Vec<Frame>) {
        self.converter().finish(out);
    }

    /// Starts over, as if the start followed the end.
    pub(super) fn rewind(&mut self) -> Result<(), Error> {
        self.go(Duration::ZERO)
    }

    pub(super) fn seek(&mut self, time: Duration) -> Result<(), Error> {
        self.converter().reset();
        self.go(time)
    }

    fn converter(&mut self) -> &mut Converter {
        match self {
            Self::File(file) => file.converter(),
            Self::Samples(samples) => &mut samples.converter,
        }
    }

    fn go(&mut self, time: Duration) -> Result<(), Error> {
        match self {
            Self::File(file) => file.go(time)?,
            Self::Samples(samples) => samples.go(time),
        }
        Ok(())
    }

    pub(super) fn duration(&self) -> Option<Duration> {
        match self {
            Self::File(file) => file.duration(),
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
