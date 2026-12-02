//! OpenType font reading for Aurea. Reads the table directory of a font or collection and the
//! tables needed to map characters, size text and draw outlines, straight from the bytes.
//!
//! Written from the OpenType and WOFF specs. `std` is on by default. Without it the crate is
//! `no_std`; `alloc` adds WOFF decoding.

#![cfg_attr(not(any(feature = "std", test)), no_std)]
#![deny(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

mod attributes;
mod data;
mod font;
mod metrics;
mod outline;
#[cfg(test)]
mod samples;
pub mod table;
#[cfg(feature = "alloc")]
pub mod woff;

pub use attributes::{Attributes, Style};
pub use data::Data;
pub use font::{Error, Font, Tag};
pub use metrics::{Decoration, Metrics};
#[cfg(feature = "alloc")]
pub use outline::Memory;
pub use outline::{OutlineError, Outlines, Pen};
