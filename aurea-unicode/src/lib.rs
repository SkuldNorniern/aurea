//! Unicode text algorithms, no std, needs `alloc`. The tables are generated from one version of
//! the Unicode Character Database by `tools/tables.py`.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

pub mod bidi;
pub mod emoji;
pub mod grapheme;
pub mod line;
mod tables;
