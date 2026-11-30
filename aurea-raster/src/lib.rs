//! CPU raster primitives for Aurea: geometry, colour, paint and the scan conversion that
//! draws them into caller-owned buffers. The crate does not allocate pixel storage or threads.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

/// Geometry.
pub mod clip;
pub mod geometry;
mod id;
pub mod image;
/// Float functions for the rasterizer, computed from `core`.
pub mod math;
/// Clamped float-to-integer conversions.
#[allow(unsafe_code)]
pub mod numeric;
/// Paint.
pub mod paint;
pub mod raster;
