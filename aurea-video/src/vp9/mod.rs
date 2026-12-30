//! VP9, in all its profiles.
// samples, coefficients and places all fit what they are turned into
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_lossless
)]

mod block;
mod chances;
mod deblock;
mod decoder;
mod frame;
mod header;
mod inter;
mod intra;
mod mode;
mod neighbour;
mod picture;
mod residual;
mod sample;
// rows as the specification lays them out
#[rustfmt::skip]
mod tables;
mod tile;
mod transform;
mod vector;

pub use decoder::Decoder;
