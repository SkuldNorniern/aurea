//! H.265, in the profiles of one view without tools for screens.
// samples, coefficients and places all fit what they are turned into
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_lossless
)]

mod coder;
mod decoder;
mod map;
mod motion;
mod paint;
mod picture;
mod quantizers;
mod queue;
mod reader;
mod references;
mod residual;
mod sets;
mod slice;
mod smooth;
// rows as the specification lays them out
#[rustfmt::skip]
mod tables;
mod transforms;
mod tree;
mod unit;
mod wave;
mod work;

pub use decoder::Decoder;
