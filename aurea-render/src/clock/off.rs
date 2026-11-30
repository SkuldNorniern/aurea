//! Without `std` there is no clock: every point in time is the same, so elapsed times are zero.

use core::time::Duration;

/// A point in time, which never moves.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Instant;

impl Instant {
    pub(crate) fn now() -> Self {
        Self
    }

    pub(crate) fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
}
