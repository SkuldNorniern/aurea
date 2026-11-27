//! CPU raster primitives for Aurea: geometry, colour, paint and the scan conversion that
//! draws them into caller-owned buffers. The crate does not allocate pixel storage or threads.

#![no_std]

extern crate alloc;

/// Geometry.
pub mod clip;
pub mod geometry;
pub mod image;
/// Float functions over `libm`.
pub mod math;
/// Clamped float-to-integer conversions.
pub mod numeric;
/// Paint.
pub mod paint;
pub mod raster;
