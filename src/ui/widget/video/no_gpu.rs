//! No GPU backend that decodes video.

use aurea_media::Codec;

use crate::render::YuvImage;
use crate::{AureaError, AureaResult};

pub(super) struct Gpu;

impl Gpu {
    pub(super) fn of_this_thread() -> Self {
        Self
    }
}

pub(super) enum Decoder {}

impl Decoder {
    pub(super) fn new(_: Gpu, _: &Codec, _: &[u8]) -> AureaResult<Self> {
        Err(AureaError::unsupported("video_codec"))
    }

    pub(super) fn decode(&mut self, _: &[u8]) -> AureaResult<YuvImage> {
        match *self {}
    }

    pub(super) fn gpu(&self) -> Gpu {
        match *self {}
    }

    pub(super) fn reset(&mut self) -> AureaResult<()> {
        match *self {}
    }

    pub(super) fn is_lost(&self) -> bool {
        match *self {}
    }

    pub(super) fn renew(&mut self) -> AureaResult<bool> {
        match *self {}
    }
}
