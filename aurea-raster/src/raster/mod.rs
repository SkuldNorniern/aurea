//! Rasterization primitives: each draw writes into a caller-owned buffer inside a clip.

pub mod band;
pub mod blend;
pub mod circle;
pub mod columns;
pub mod fill;
pub mod glyph;
pub mod gradient;
pub mod image;
pub mod path;
pub mod pixel;
pub mod rect;
pub mod round_rect;
pub mod sample;
mod simd;
pub mod stroke;
