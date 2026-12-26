//! Video decoded on the GPU, packet by packet.

use std::sync::Arc;

use aurea_media::Codec;
use aurea_media::h264::Config;
use aurea_render::ZenGpuVideoDecoder;

use super::packets::Packet;
use crate::render::{DefaultGpu, YuvImage, YuvTransfer, ZenGpuContext};
use crate::{AureaError, AureaResult};

/// The device to decode on.
#[derive(Clone)]
pub(super) struct Gpu(Option<DefaultGpu>);

impl Gpu {
    /// The one the canvases of this thread draw with.
    pub(super) fn of_this_thread() -> Self {
        Self(DefaultGpu::of_this_thread())
    }

    pub(super) fn given(context: Arc<ZenGpuContext>) -> Self {
        Self(Some(DefaultGpu::Open(context)))
    }
}

/// What tells a decoder its stream.
enum Start {
    H264(Config),
    /// The first packet.
    Vp9(Vec<u8>),
    Av1 {
        header: Vec<u8>,
        first: Vec<u8>,
    },
}

impl Start {
    fn open(
        &self,
        context: &Arc<ZenGpuContext>,
        transfer: YuvTransfer,
    ) -> AureaResult<ZenGpuVideoDecoder> {
        let decoder = match self {
            Self::H264(config) => {
                let sets: Vec<&[u8]> = config.sets().iter().map(Vec::as_slice).collect();
                ZenGpuVideoDecoder::h264(context, &sets)
            }
            Self::Vp9(first) => ZenGpuVideoDecoder::vp9(context, first),
            Self::Av1 { header, first } => ZenGpuVideoDecoder::av1(context, header, first),
        }?;
        decoder.with_transfer(transfer)
    }
}

pub(super) struct Decoder {
    decoder: ZenGpuVideoDecoder,
    start: Start,
    /// What the file tells, for a stream that does not.
    transfer: YuvTransfer,
}

impl Decoder {
    /// A decoder for the stream that starts with `packet`.
    pub(super) fn new(gpu: Gpu, packet: &Packet<'_>) -> AureaResult<Self> {
        let first = packet.data;
        let start = match packet.codec {
            Codec::H264(config) => Start::H264(config.clone()),
            Codec::Vp9 => Start::Vp9(first.to_vec()),
            Codec::Av1(header) => Start::Av1 {
                header: header.clone(),
                first: first.to_vec(),
            },
            _ => return Err(AureaError::CodecUnsupported("video")),
        };
        let context = gpu.0.and_then(DefaultGpu::wait);
        let none = || AureaError::GpuUnavailable("the canvas draws without one".into());
        let context = context.ok_or_else(none)?;
        let transfer = YuvTransfer::from_code(packet.transfer);
        let decoder = if context.is_lost() {
            start.open(&context.replacement()?, transfer)?
        } else {
            start.open(&context, transfer)?
        };
        Ok(Self {
            decoder,
            start,
            transfer,
        })
    }

    pub(super) fn decode(&mut self, packet: &[u8]) -> AureaResult<YuvImage> {
        match &self.start {
            Start::H264(config) => {
                let units: Vec<&[u8]> = config.units(packet).collect();
                self.decoder.decode(&units)
            }
            Start::Vp9(_) | Start::Av1 { .. } => self.decoder.decode(&[packet]),
        }
    }

    /// The device it decodes on.
    pub(super) fn gpu(&self) -> Gpu {
        Gpu::given(Arc::clone(self.decoder.context()))
    }

    /// Has it wait for a key frame, after a seek.
    pub(super) fn reset(&mut self) -> AureaResult<()> {
        self.decoder.reset()
    }

    pub(super) fn is_lost(&self) -> bool {
        self.decoder.context().is_lost()
    }

    /// Whether the device was lost. The decoder is then a new one, on the device the canvases go on
    /// with.
    pub(super) fn renew(&mut self) -> AureaResult<bool> {
        let lost = self.is_lost();
        if lost {
            let replacement = self.decoder.context().replacement()?;
            self.decoder = self.start.open(&replacement, self.transfer)?;
        }
        Ok(lost)
    }

    #[cfg(all(test, not(target_vendor = "apple")))]
    pub(super) fn context(&self) -> &Arc<ZenGpuContext> {
        self.decoder.context()
    }
}
