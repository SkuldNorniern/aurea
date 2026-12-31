//! Reads the packets of media files. [`mp4::Reader`] and [`webm::Reader`] each follow one [`Track`]
//! of a file. Those of sound files are in [`wav`], [`mp3`], [`flac`] and [`ogg`]. The [`Codec`]
//! tells what decodes the packets.
//! [`stream::Buffer`] takes MP4, WebM and MPEG-TS in pieces, as they are downloaded, and
//! [`hls::Playlist`] tells where the pieces of an HLS stream are.
//!
//! The crate is `no_std` and needs `alloc`. The `std` feature adds `stream::MediaSource`, which
//! plays while an app fills it, and `Stream`, which fills one from the address of an HLS or
//! DASH stream.

#![no_std]

extern crate alloc;

#[cfg(any(test, feature = "std"))]
extern crate std;

mod av1;
mod clock;
pub mod flac;
pub mod hls;
#[cfg(feature = "std")]
mod load;
pub mod mp3;
pub mod mp4;
pub mod nal;
pub mod ogg;
pub mod pcm;
mod seal;
mod source;
pub mod stream;
pub mod subtitles;
mod tracks;
mod ts;
mod url;
pub mod wav;
pub mod webm;
mod xml;

use alloc::vec::Vec;
use core::error::Error as CoreError;
use core::fmt::{Display, Formatter, Result as FmtResult};

#[cfg(feature = "aurea")]
use aurea_foundation::AureaError;

#[cfg(feature = "std")]
pub use load::{Body, Loader, Quality, Request, Response, Stream};
pub use source::Source;
pub use tracks::{Label, Tracks};

/// Which track of a file a reader follows: the first of its kind in a codec this crate knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Track {
    /// The picture.
    Video,
    /// The sound.
    Sound,
    /// The text shown over the picture.
    Subtitles,
}

impl Track {
    pub(crate) const ALL: [Self; 3] = [Self::Video, Self::Sound, Self::Subtitles];
}

/// The code of [`stream::Format::transfer`] for one that is not told.
pub(crate) const UNTOLD: u8 = 2;

/// What the packets of a track hold.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Codec {
    /// VP8 video.
    Vp8,
    /// VP9 video.
    Vp9,
    /// AV1 video, with the units that go before its first packet. There may be none.
    Av1(Vec<u8>),
    /// H.264 video, its units cut out by the [`Config`](nal::Config).
    H264(nal::Config),
    /// H.265 video, its units cut out by the [`Config`](nal::Config).
    H265(nal::Config),
    /// AAC sound, with the `AudioSpecificConfig` its decoder needs.
    Aac(Vec<u8>),
    /// MP3 sound.
    Mp3 {
        /// Samples in a second, of each channel.
        rate: u32,
        /// How many channels there are.
        channels: u8,
    },
    /// Opus sound.
    Opus {
        /// How many channels a packet decodes to.
        channels: u8,
        /// How much louder to play it, in 1/256 dB.
        gain: i16,
    },
    /// Vorbis sound, with the two headers its decoder needs.
    Vorbis {
        /// The first header.
        info: Vec<u8>,
        /// The third one.
        setup: Vec<u8>,
    },
    /// FLAC sound, with the `STREAMINFO` its decoder needs.
    Flac([u8; 34]),
    /// Sound that is not compressed.
    Pcm(pcm::Layout),
    /// Text to show over the picture.
    Subtitles(subtitles::Format),
}

/// Why a file was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Truncated or inconsistent.
    Damaged,
    /// Valid, in a feature this crate does not read, or without the track asked for.
    Unsupported,
    /// A part is larger than read, or its memory could not be reserved.
    TooLarge,
    /// A part could not be loaded.
    NotLoaded,
    /// It is encrypted, and there is no key.
    NoKey,
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str(match self {
            Self::Damaged => "damaged media file",
            Self::Unsupported => "unsupported media file",
            Self::TooLarge => "media file too large",
            Self::NotLoaded => "media not loaded",
            Self::NoKey => "no key for encrypted media",
        })
    }
}

impl CoreError for Error {}

#[cfg(feature = "aurea")]
impl From<Error> for AureaError {
    fn from(error: Error) -> Self {
        match error {
            Error::Damaged | Error::NotLoaded | Error::NoKey => Self::ElementOperationFailed,
            Error::Unsupported => Self::CodecUnsupported("media file"),
            Error::TooLarge => Self::ReadLimitExceeded,
        }
    }
}
