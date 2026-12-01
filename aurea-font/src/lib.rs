//! OpenType font reading from `core` alone: the table directory of a font or collection, and the
//! tables Aurea needs to map characters and size text. Reads the bytes in place; nothing is copied.
//!
//! Written from the OpenType specification.

#![no_std]
#![deny(unsafe_code)]

#[cfg(test)]
extern crate std;

mod data;
mod font;
pub mod table;

pub use data::Data;
pub use font::{Error, Font, Tag};
