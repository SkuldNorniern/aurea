//! Hands packets to the GPU.

use alloc::sync::Arc;

use zengpu::hal::{GpuDevice, GpuError, VideoCodec, VideoDecoderHandle, VideoPlanes};

use super::picture::{Picture, Planes, Pool};
use super::{Context, failed};
use crate::{Error, YuvTransfer};

/// Decodes 4:2:0 video: progressive 8-bit H.264, and VP9 and AV1 of 8 or 10 bits.
pub(crate) struct Decoder {
    decoder: VideoDecoderHandle,
    pool: Arc<Pool>,
}

impl Decoder {
    /// `units` tell the format: the parameter sets of H.264, or the header and the first packet of
    /// others. Light of video that does not tell it follows `transfer`.
    pub(crate) fn new(
        context: &Arc<dyn Context>,
        codec: VideoCodec,
        units: &[&[u8]],
        transfer: YuvTransfer,
    ) -> Result<Self, Error> {
        let device = context.device();
        let decoder = device.create_video_decoder(codec, units).map_err(failed)?;
        let pool = device
            .video_info(decoder)
            .and_then(|info| Pool::new(context, info, transfer));
        match pool {
            Ok(pool) => Ok(Self {
                decoder,
                pool: Arc::new(pool),
            }),
            Err(error) => {
                device.destroy_video_decoder(decoder);
                Err(failed(error))
            }
        }
    }

    /// Decodes one picture. It does not wait for the GPU, so a picture that fails there may be told
    /// by a later call.
    pub(crate) fn decode(&mut self, units: &[&[u8]]) -> Result<Picture, Error> {
        let planes = self.pool.take().map_err(failed)?;
        let error = match self.submit(units, planes) {
            Ok(picture) => return Ok(picture),
            Err(error) => error,
        };
        // the stream may have gone on to another size or other colours
        let device = self.pool.context.device();
        let info = device.video_info(self.decoder).map_err(failed)?;
        if info == self.pool.info {
            return Err(failed(error));
        }
        let pool = Pool::new(&self.pool.context, info, self.pool.transfer).map_err(failed)?;
        self.pool = Arc::new(pool);
        let planes = self.pool.take().map_err(failed)?;
        self.submit(units, planes).map_err(failed)
    }

    fn submit(&self, units: &[&[u8]], planes: Planes) -> Result<Picture, GpuError> {
        // given back to the pool when it is dropped
        let picture = Picture::new(&self.pool, planes);
        let device = self.pool.context.device();
        let target = VideoPlanes {
            luma: planes.luma,
            chroma: planes.chroma,
        };
        device.decode_video(self.decoder, units, target)?;
        Ok(picture)
    }

    /// Forgets the pictures decoded so far, for a jump to a key frame.
    pub(crate) fn reset(&mut self) -> Result<(), Error> {
        let device = self.pool.context.device();
        device.reset_video_decoder(self.decoder).map_err(failed)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let device = self.pool.context.device();
        device.destroy_video_decoder(self.decoder);
    }
}
