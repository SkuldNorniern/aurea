//! Tables of the specification.

mod defaults;
mod moves;
mod noise;
mod scan;
mod steps;
mod taps;

pub(super) use defaults::{COEFFICIENTS, MODES};
pub(super) use moves::MOVES;
pub(super) use noise::NOISE;
pub(super) use scan::{Order, scan};
pub(super) use steps::{AC, DC};
pub(super) use taps::{BENT, BETWEEN};

/// Quantizer matrices: for each of 15 levels, of luma, then chroma, the lower triangle of the one
/// of 32 by 32, then the one of 16 by 32. All others are parts of these.
pub(super) static MATRICES: &[u8; 31200] = include_bytes!("matrices.bin");
