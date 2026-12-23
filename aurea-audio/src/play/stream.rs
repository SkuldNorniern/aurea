//! Samples the app makes while they play.

use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::convert::Converter;
use super::voice::AHEAD;
use super::{Error, Frame, Playback, RATE, engine};

/// Plays samples as the app writes them, such as those of a synthesizer, a game or a call.
///
/// ```no_run
/// use aurea_audio::play::Stream;
///
/// # fn next_samples() -> Vec<f32> { vec![0.0; 480] }
/// # fn f() -> Result<(), aurea_audio::play::Error> {
/// let stream = Stream::new(48_000, 1)?;
/// // each time there is room, from any thread:
/// while stream.queued().as_millis() < 100 {
///     stream.write(&next_samples());
/// }
/// # Ok(())
/// # }
/// ```
pub struct Stream {
    playback: Playback,
    writer: Mutex<Writer>,
}

struct Writer {
    converter: Converter,
    frames: Vec<Frame>,
}

impl Debug for Stream {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Stream")
            .field("queued", &self.queued())
            .field("playback", &self.playback)
            .finish_non_exhaustive()
    }
}

impl Stream {
    /// Takes `rate` samples a second of each channel. [`Error::Unsupported`] for more than eight
    /// channels, or a rate no sound has.
    pub fn new(rate: u32, channels: u8) -> Result<Self, Error> {
        let converter = Converter::new(rate, channels)?;
        Ok(Self {
            playback: Playback::written(),
            writer: Mutex::new(Writer {
                converter,
                frames: Vec::new(),
            }),
        })
    }

    /// Adds samples from -1 to 1, one of each channel in turn. They play after those written
    /// before, and where none are there in time it is silent. Never blocks.
    ///
    /// Gives `false`, and takes none, when there is a quarter of a second waiting to be played.
    #[allow(clippy::must_use_candidate)]
    pub fn write(&self, samples: &[f32]) -> bool {
        let writer = self.writer.lock();
        let mut writer = writer.unwrap_or_else(PoisonError::into_inner);
        if self.playback.voice().lock().queued() >= AHEAD {
            return false;
        }
        let Writer { converter, frames } = &mut *writer;
        frames.clear();
        converter.push(samples, frames);
        self.playback.voice().lock().add(frames);
        engine::get().stir();
        true
    }

    /// How much is still to be played.
    #[must_use]
    pub fn queued(&self) -> Duration {
        let count = self.playback.voice().lock().queued();
        Duration::from_secs_f64(count as f64 / f64::from(RATE))
    }

    /// To pause it, and for its volume. Its position is how much was heard.
    #[must_use]
    pub fn playback(&self) -> &Playback {
        &self.playback
    }
}

impl Drop for Stream {
    /// What was written still plays.
    fn drop(&mut self) {
        self.playback.voice().lock().finish();
    }
}
