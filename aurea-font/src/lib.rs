//! OpenType font reading for Aurea. Reads the table directory of a font or collection and the
//! tables needed to map characters, size text and draw outlines, straight from the bytes.
//!
//! Written from the OpenType and WOFF specs. `std` is on by default. Without it the crate is
//! `no_std`. `alloc` adds WOFF decoding and variable TrueType outlines.
//!
//! ```
//! use aurea_font::{Font, Pen};
//!
//! struct Count(usize);
//! impl Pen for Count {
//!     fn move_to(&mut self, _: f32, _: f32) {}
//!     fn line_to(&mut self, _: f32, _: f32) { self.0 += 1 }
//!     fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) { self.0 += 1 }
//!     fn cubic_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) { self.0 += 1 }
//!     fn close(&mut self) {}
//! }
//!
//! fn segments(font: &Font, glyph: u16) -> usize {
//!     let mut pen = Count(0);
//!     // 16 px per em, an empty glyph like space draws nothing
//!     font.draw(glyph, 16.0, &mut pen).map_or(0, |()| pen.0)
//! }
//! ```

#![cfg_attr(not(any(feature = "std", test)), no_std)]
#![deny(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

mod attributes;
mod bitmap;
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
pub use bitmap::ColorBitmap;
pub use data::Data;
pub use font::{Error, Font, Tag};
pub use metrics::{Decoration, Metrics};
#[cfg(feature = "alloc")]
pub use outline::Memory;
pub use outline::{OutlineError, Outlines, Pen};
