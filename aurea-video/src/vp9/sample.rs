//! How samples of one byte or two are smoothed.

use super::deblock::{self, Line, Reach};
use crate::common::sample::Sample as Common;

pub(super) trait Sample: Common {
    /// Smooths edges, with the limits of each.
    fn smooth(line: Line<'_, Self>, reach: Reach, limits: [[u16; 3]; 2], depth: u8) {
        deblock::smooth(line, reach, limits, depth);
    }
}

impl Sample for u8 {
    fn smooth(line: Line<'_, Self>, reach: Reach, limits: [[u16; 3]; 2], _: u8) {
        deblock::smooth_bytes(line, reach, limits);
    }
}

impl Sample for u16 {}
