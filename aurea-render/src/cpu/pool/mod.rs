//! The threads row bands draw on. With `std`, a set kept between frames; without it, bands draw on
//! the caller's thread.

#[cfg(not(feature = "std"))]
mod off;
#[cfg(feature = "std")]
mod on;

#[cfg(not(feature = "std"))]
pub(super) use off::{cores, release, run};
#[cfg(feature = "std")]
pub(super) use on::{cores, release, run};
