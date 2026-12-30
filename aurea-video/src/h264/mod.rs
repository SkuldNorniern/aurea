//! H.264, in all profiles of whole pictures.
// samples, coefficients and places all fit what they are turned into
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_lossless
)]

mod bits;
mod cabac;
mod cavlc;
mod cell;
mod coder;
mod deblock;
mod decoder;
mod direct;
mod inter;
mod intra;
mod levels;
mod macroblock;
mod motion;
mod near;
mod paint;
mod picture;
mod pool;
mod references;
mod residual;
mod sets;
mod slice;
mod store;
// rows as the specification lays them out
#[rustfmt::skip]
mod tables;
mod transform;
mod unit;
mod wave;
mod work;

pub use decoder::Decoder;
