//! CPU raster primitives for Aurea: geometry, colour, paint and the scan conversion that
//! draws them into caller-owned buffers. The crate does not allocate pixel storage or threads.
//!
//! ```
//! use aurea_raster::clip::ClipBox;
//! use aurea_raster::geometry::rect::Rect;
//! use aurea_raster::paint::color::Color;
//! use aurea_raster::paint::{BlendMode, Paint};
//! use aurea_raster::raster::band::Band;
//! use aurea_raster::raster::rect;
//!
//! let (w, h) = (4, 4);
//! let mut buf = vec![0u32; 16];
//! let paint = Paint::new().color(Color::rgb(255, 0, 0));
//! rect::draw(
//!     &Rect::new(1.0, 1.0, 2.0, 2.0),
//!     &paint,
//!     BlendMode::Normal,
//!     &mut Band::whole(&mut buf),
//!     w,
//!     ClipBox::surface(w, h),
//! );
//! assert_eq!(buf[5], 0xffff_0000);
//! ```

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

/// Pixel-space clip box.
// for the renderer, no stability promise
#[doc(hidden)]
pub mod clip;
/// Points, rectangles and paths.
pub mod geometry;
#[doc(hidden)]
pub mod id;
pub mod image;
/// Float math, from `aurea-math`.
pub use aurea_math as math;
/// Clamped float-to-integer conversions.
// for the renderer, no stability promise
#[doc(hidden)]
#[allow(unsafe_code)]
pub mod numeric;
/// Paint.
pub mod paint;
// for the renderer, no stability promise
#[doc(hidden)]
pub mod raster;
