//! Decodes sound in software, and plays it.
//!
//! The decoders of [`aac`], [`mp3`], [`opus`], [`vorbis`] and [`flac`] turn packets into samples
//! from -1 to 1, one of each channel in turn. `aurea-media` takes the packets out of a file.
//!
//! With the `play` feature, `play` puts sound on the speaker. Without it the crate is `no_std` and
//! needs `alloc`.

#![cfg_attr(not(feature = "play"), no_std)]

extern crate alloc;

#[cfg(all(test, not(feature = "play")))]
extern crate std;

pub mod aac;
mod bits;
pub mod flac;
mod mdct;
pub mod mp3;
pub mod opus;
#[cfg(feature = "play")]
pub mod play;
pub mod vorbis;

use core::error::Error as CoreError;
use core::fmt::{Display, Formatter, Result as FmtResult};

/// Why a packet was not decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Truncated or inconsistent.
    Damaged,
    /// Valid, in a feature this crate does not decode.
    Unsupported,
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str(match self {
            Self::Damaged => "damaged sound",
            Self::Unsupported => "unsupported sound",
        })
    }
}

impl CoreError for Error {}
