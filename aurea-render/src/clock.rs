//! The clock frame timings read. With `std`, the system's monotonic clock; without it, a stand-in
//! that reads zero, so the timings come out empty.

#[cfg(feature = "std")]
pub(crate) use std::time::Instant;

#[cfg(not(feature = "std"))]
mod off;
#[cfg(not(feature = "std"))]
pub(crate) use off::Instant;
