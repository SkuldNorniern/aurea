//! What the decoders share.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

pub(crate) mod bool;
pub(crate) mod crew;
pub(crate) mod grid;
pub(crate) mod lane;
pub(crate) mod picture;
pub(crate) mod window;
