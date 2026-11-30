//! The buffers the row draws share: the image draw's own, the clip and effect passes', and the
//! gradient ramp.

use super::effect::EffectScratch;
use super::mask::ClipScratch;
use alloc::vec::Vec;
use aurea_raster::raster::image::ImageScratch as DrawScratch;

#[derive(Default)]
pub(crate) struct ImageScratch {
    pub(crate) draw: DrawScratch,
    pub(crate) clip: ClipScratch,
    pub(crate) effect: EffectScratch,
    pub(crate) ramp: Vec<usize>,
}
