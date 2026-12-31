//! Decodes VP8, VP9, AV1, H.264 and H.265 in software, and with the feature `zengpu` VP9, AV1 and
//! H.264 on the GPU.
//!
//! [`Decoder`] is for all of them, and picks who decodes a stream. The modules have the software
//! decoders alone.
//!
//! [`vp8::Decoder`], [`vp9::Decoder`], [`h264::Decoder`] and [`h265::Decoder`] turn packets into
//! [`Frame`]s, YUV 4:2:0, and [`Frame::to_rgba`] converts them.
//! [`av1::Decoder`] gives [`av1::Still`]s, in any layout and depth, and [`av1::decode_still`] reads
//! the picture of an AVIF file, which `aurea-image` opens. `aurea-media` takes the packets out of a
//! WebM or MP4 file.
//!
//! Sizes are checked against a cap the caller states before memory is reserved for them. The crate
//! is `no_std` and needs `alloc`.

#![no_std]

extern crate alloc;

#[cfg(any(test, feature = "threads", feature = "zengpu"))]
extern crate std;

pub mod av1;
mod colors;
mod common;
mod decoder;
mod frame;
#[cfg(feature = "zengpu")]
pub mod gpu;
pub mod h264;
pub mod h265;
mod rgba;
pub mod vp8;
pub mod vp9;

use core::error::Error as CoreError;
use core::fmt::{Display, Formatter, Result as FmtResult};

pub use colors::{YuvColors, YuvMatrix, YuvTransfer, YuvWeights};
pub use decoder::{Decoder, Picture};
pub use frame::{Frame, Plane};

/// Why a packet was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Truncated or inconsistent, or a frame that builds on one that was not decoded.
    Damaged,
    /// Valid, in a feature this crate does not read.
    Unsupported,
    /// Larger than the cap allows, or its memory could not be reserved.
    TooLarge,
    /// The GPU it was decoded on is gone, after a driver reset or its removal.
    DeviceLost,
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str(match self {
            Self::Damaged => "damaged video",
            Self::Unsupported => "unsupported video",
            Self::TooLarge => "video too large",
            Self::DeviceLost => "lost the GPU that decoded the video",
        })
    }
}

impl CoreError for Error {}
