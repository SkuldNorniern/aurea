//! What the decoders share.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
pub(crate) mod avx2;
pub(crate) mod bits;
pub(crate) mod block;
pub(crate) mod bool;
pub(crate) mod crew;
pub(crate) mod deep;
pub(crate) mod edge;
pub(crate) mod grid;
pub(crate) mod lane;
pub(crate) mod layout;
pub(crate) mod nal;
pub(crate) mod pack;
pub(crate) mod picture;
pub(crate) mod pool;
pub(crate) mod sample;
pub(crate) mod weigh;
pub(crate) mod window;
