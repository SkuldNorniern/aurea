//! Reads the packets of MP4, WebM and WAV files. [`mp4::Reader`] and [`webm::Reader`] each follow
//! one [`Track`] of a file, [`wav::Reader`] its sound. The [`Codec`] tells what decodes the packets.
//!
//! The crate is `no_std` and needs `alloc`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod h264;
pub mod mp4;
pub mod pcm;
mod source;
pub mod wav;
pub mod webm;

use alloc::vec::Vec;
use core::error::Error as CoreError;
use core::fmt::{Display, Formatter, Result as FmtResult};

pub use source::Source;

/// Which track of a file a reader follows: the first of its kind in a codec this crate knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Track {
    /// The picture.
    Video,
    /// The sound.
    Sound,
}

/// What the packets of a track hold.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Codec {
    /// VP8 video.
    Vp8,
    /// VP9 video.
    Vp9,
    /// H.264 video, its units cut out by the [`Config`](h264::Config).
    H264(h264::Config),
    /// AAC sound, with the `AudioSpecificConfig` its decoder needs.
    Aac(Vec<u8>),
    /// Opus sound.
    Opus {
        /// How many channels a packet decodes to.
        channels: u8,
        /// How much louder to play it, in 1/256 dB.
        gain: i16,
    },
    /// Sound that is not compressed.
    Pcm(pcm::Layout),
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
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str(match self {
            Self::Damaged => "damaged media file",
            Self::Unsupported => "unsupported media file",
            Self::TooLarge => "media file too large",
        })
    }
}

impl CoreError for Error {}
