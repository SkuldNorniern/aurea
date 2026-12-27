//! A sound that can be played.

use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::fs::{metadata, read};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aurea_media::stream::MediaSource;

use super::feed::Origin;
use super::file::Input;
use super::voice::Voice;
use super::{Error, Playback};

/// A file up to this size is kept in memory.
const SMALL: u64 = 1 << 20;

/// A sound that can be played, any number of times and over itself. Clones are cheap.
///
/// It reads WAV, MP3, FLAC and Ogg files, MP4 and M4A files with AAC, and WebM files with Opus or
/// Vorbis. Large ones are read as they play.
#[derive(Clone)]
pub struct Sound {
    origin: Origin,
    duration: Option<Duration>,
    volume: f32,
    is_looping: bool,
}

impl Debug for Sound {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Sound")
            .field("duration", &self.duration())
            .field("volume", &self.volume)
            .field("is_looping", &self.is_looping)
            .finish_non_exhaustive()
    }
}

impl Sound {
    /// The sound of the file at `path`.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let size = metadata(path).map_err(|error| Error::file(path, &error))?;
        if size.len() > SMALL {
            return Self::new(Origin::File(Input::Path(path.into()), 0));
        }
        Self::from_bytes(read(path).map_err(|error| Error::file(path, &error))?)
    }

    /// The sound of a whole file in `bytes`.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Self, Error> {
        Self::new(Origin::File(Input::Bytes(bytes.into()), 0))
    }

    /// Samples from -1 to 1, one of each channel in turn, with `rate` of each in a second. For
    /// samples made while they play there is [`Stream`](super::Stream).
    pub fn from_samples(
        samples: impl Into<Arc<[f32]>>,
        rate: u32,
        channels: u8,
    ) -> Result<Self, Error> {
        Self::new(Origin::Samples {
            samples: samples.into(),
            rate,
            channels,
        })
    }

    /// The sound of a stream, which can play before all of it is there. Where a part is missing it
    /// waits for it.
    #[must_use]
    pub fn from_media(source: &MediaSource) -> Self {
        Self {
            origin: Origin::Stream(source.clone()),
            duration: None,
            volume: 1.0,
            is_looping: false,
        }
    }

    fn new(origin: Origin) -> Result<Self, Error> {
        let duration = origin.open()?.duration();
        Ok(Self {
            origin,
            duration,
            volume: 1.0,
            is_looping: false,
        })
    }

    /// Another track of an MP4 or WebM file than the first, as in another language. `index` counts
    /// those that [`Tracks::read`](aurea_media::Tracks::read) lists.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when there is no such track.
    pub fn track(self, index: usize) -> Result<Self, Error> {
        let Origin::File(input, _) = self.origin else {
            return Err(Error::Unsupported);
        };
        let origin = Origin::File(input, index);
        Ok(Self {
            duration: origin.open()?.duration(),
            origin,
            ..self
        })
    }

    /// How loud it starts, from 0 to 1. More than 1 is louder than the file.
    #[must_use]
    pub fn volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }

    /// Whether it starts over at its end. Off by default.
    #[must_use]
    pub fn looping(mut self, looping: bool) -> Self {
        self.is_looping = looping;
        self
    }

    /// How long it is, when the file says so.
    #[must_use]
    pub fn duration(&self) -> Option<Duration> {
        match &self.origin {
            Origin::Stream(source) => source.duration(),
            _ => self.duration,
        }
    }

    /// Plays it from the start. It goes on when the [`Playback`] is dropped.
    #[allow(clippy::must_use_candidate)]
    pub fn play(&self) -> Playback {
        Playback::start(self.origin.clone(), self.voice())
    }

    /// Reads the start of it, for [`Playback::play`] to play it sooner.
    #[must_use]
    pub fn prepare(&self) -> Playback {
        let voice = self.voice();
        voice.lock().is_paused = true;
        Playback::start(self.origin.clone(), voice)
    }

    fn voice(&self) -> Voice {
        Voice::new(self.volume, self.is_looping, self.duration())
    }
}
