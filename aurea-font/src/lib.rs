//! OpenType font reading from `core` alone: the table directory of a font or collection, and the
//! tables Aurea needs to map characters and size text. Reads the bytes in place; nothing is copied.
//!
//! Written from the OpenType specification. The `std` feature (default) links std; without it the
//! crate is `no_std` and reads the same.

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
