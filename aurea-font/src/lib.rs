//! OpenType font reading for Aurea. Reads the table directory of a font or collection and the
//! tables needed to map characters, size text and draw outlines, straight from the bytes.
//!
//! Written from the OpenType spec. `std` is on by default, off it is `no_std` and works the same.

#![cfg_attr(not(any(feature = "std", test)), no_std)]
#![deny(unsafe_code)]

mod attributes;
mod data;
mod font;
mod metrics;
mod outline;
#[cfg(test)]
mod samples;
pub mod table;

pub use attributes::{Attributes, Style};
pub use data::Data;
pub use font::{Error, Font, Tag};
pub use metrics::{Decoration, Metrics};
pub use outline::{OutlineError, Outlines, Pen};
