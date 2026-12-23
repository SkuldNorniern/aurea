//! What the index in a file tells.

use core::ops::Range;
use core::time::Duration;

/// Packets that can be loaded without the others.
pub(crate) struct Indexed {
    /// When they play.
    pub(crate) time: Range<Duration>,
    /// Where they are in the file.
    pub(crate) range: Range<u64>,
}
