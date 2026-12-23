//! Plays sound: files, samples in memory, and samples the app makes as it goes.
//!
//! ```no_run
//! use aurea_audio::play::Sound;
//!
//! # fn f() -> Result<(), aurea_audio::play::Error> {
//! let click = Sound::from_path("click.wav")?;
//! click.play();
//! let music = Sound::from_path("music.m4a")?.looping(true).volume(0.4).play();
//! music.pause();
//! # Ok(())
//! # }
//! ```
//!
//! Sounds play at once, on the speaker the user chose, and move along when another is chosen.
//! Without a speaker they play on unheard, so what waits for them goes on.

mod convert;
mod decoding;
mod device;
mod engine;
mod feed;
mod file;
mod packets;
mod playback;
mod rate;
mod sound;
mod stream;
mod voice;

use std::error::Error as StdError;
use std::fmt::{Display, Formatter, Result as FmtResult};
use std::io::{Error as IoError, ErrorKind};
use std::path::{Path, PathBuf};

#[cfg(feature = "aurea")]
use aurea_foundation::AureaError;
use aurea_media::Error as MediaError;

use crate::Error as DecodeError;

pub use playback::Playback;
pub use sound::Sound;
pub use stream::Stream;

/// The samples in a second of what is mixed.
const RATE: u32 = 48_000;

/// A sample of the left and one of the right.
type Frame = [f32; 2];

/// How loud all sound is, from 0 to 1.
#[must_use]
pub fn volume() -> f32 {
    engine::get().volume()
}

/// Makes all sound louder or quieter, on top of the volume of each. 1 at the start.
pub fn set_volume(volume: f32) {
    engine::get().set_volume(volume);
}

/// Why a sound does not play.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The file would not open or read.
    File {
        /// Which file.
        path: PathBuf,
        /// What went wrong.
        kind: ErrorKind,
    },
    /// Truncated or inconsistent.
    Damaged,
    /// A format or a codec that is not decoded, or a file without sound.
    Unsupported,
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        match self {
            Self::File { path, kind } => write!(f, "{}: {kind}", path.display()),
            Self::Damaged => f.write_str("damaged sound"),
            Self::Unsupported => f.write_str("unsupported sound"),
        }
    }
}

impl StdError for Error {}

impl Error {
    fn file(path: &Path, error: &IoError) -> Self {
        Self::File {
            path: path.into(),
            kind: error.kind(),
        }
    }
}

#[cfg(feature = "aurea")]
impl From<Error> for AureaError {
    fn from(error: Error) -> Self {
        match error {
            Error::File {
                path,
                kind: ErrorKind::NotFound,
            } => Self::file_not_found(path),
            Error::File { .. } => Self::PlatformError(-1),
            Error::Damaged => Self::ElementOperationFailed,
            Error::Unsupported => Self::unsupported("sound_codec"),
        }
    }
}

impl From<DecodeError> for Error {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::Damaged => Self::Damaged,
            DecodeError::Unsupported => Self::Unsupported,
        }
    }
}

impl From<MediaError> for Error {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Unsupported => Self::Unsupported,
            _ => Self::Damaged,
        }
    }
}
