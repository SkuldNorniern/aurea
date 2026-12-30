//! No GPU backend that decodes video.

use aurea_media::Codec;

use super::packets::Packet;
use crate::render::YuvImage;
use crate::{AureaError, AureaResult};

#[derive(Clone)]
pub(super) struct Gpu;

impl Gpu {
    pub(super) fn of_this_thread() -> Self {
        Self
    }
}

pub(super) enum Decoder {}

impl Decoder {
    pub(super) fn new(_: Gpu, packet: &Packet<'_>) -> AureaResult<Self> {
        Err(match packet.codec {
            Codec::H264(_) => AureaError::MissingFeature {
                what: "H.264 video",
                feature: "zengpu",
            },
            _ => AureaError::CodecUnsupported("video"),
        })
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
