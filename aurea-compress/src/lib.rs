//! zlib and DEFLATE without std, written from the RFCs. Each decoder gets the output size up
//! front and never goes past it.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

mod adler;
pub mod zlib;

/// Why a stream did not decompress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Cut short, broken, or not the given size.
    Damaged,
    /// Valid, but uses something not read here, like a preset dictionary.
    Unsupported,
    /// Couldn't allocate the output.
    TooLarge,
}
