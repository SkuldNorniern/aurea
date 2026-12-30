//! No GPU backend that decodes video.

use aurea_video::Decoder;

#[derive(Clone)]
pub(super) struct Gpu;

impl Gpu {
    pub(super) fn of_this_thread() -> Self {
        Self
    }

    pub(super) fn or_of(self, _: &Decoder) -> Self {
        self
    }

    pub(super) fn give(self, decoder: Decoder) -> Decoder {
        decoder
    }
}
