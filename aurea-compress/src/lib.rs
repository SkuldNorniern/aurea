//! zlib (RFC 1950) and DEFLATE (RFC 1951) decoding and encoding, no std, needs `alloc`. The
//! output size is given up front to decode, and decoding fails rather than write past it.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

mod adler;
pub mod zlib;

/// Why a stream did not decompress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Cut short or broken, bad checksum, or output not the given size.
    Damaged,
    /// Valid, but uses something not read here, like a preset dictionary.
    Unsupported,
    /// The output buffer could not be reserved. The size is too big for memory.
    TooLarge,
}
