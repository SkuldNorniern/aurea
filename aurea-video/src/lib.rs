//! Decodes VP8 video in software, and reads WebM and MP4 files.
//!
//! [`vp8::Decoder`] turns packets into [`Frame`]s, and [`webm::Reader`] takes the packets out of a
//! WebM file. A [`Frame`] is YUV 4:2:0, and [`Frame::to_rgba`] converts it. [`mp4::Reader`] takes
//! the H.264 packets out of an MP4 file, for a decoder of the caller's.
//!
//! Sizes are checked against a cap the caller states before memory is reserved for them. The crate
//! is `no_std` and needs `alloc`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

mod colors;
mod frame;
pub mod h264;
pub mod mp4;
mod rgba;
mod source;
pub mod vp8;
pub mod webm;

use core::error::Error as CoreError;
use core::fmt::{Display, Formatter, Result as FmtResult};

pub use colors::{YuvColors, YuvMatrix, YuvWeights};
pub use frame::{Frame, Plane};
pub use source::Source;

/// Why a file or a packet was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Truncated or inconsistent, or a frame that builds on one that was not decoded.
    Damaged,
    /// Valid, in a feature this crate does not read.
    Unsupported,
    /// Larger than the cap allows, or its memory could not be reserved.
    TooLarge,
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str(match self {
            Self::Damaged => "damaged video",
            Self::Unsupported => "unsupported video",
            Self::TooLarge => "video too large",
        })
    }
}

impl CoreError for Error {}
