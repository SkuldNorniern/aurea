//! Decodes AAC sound in software.
//!
//! [`aac::Decoder`] turns packets into samples from -1 to 1, one of each channel in turn.
//! `aurea-media` takes the packets out of a file.
//!
//! The crate is `no_std` and needs `alloc`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod aac;
mod bits;
mod mdct;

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
