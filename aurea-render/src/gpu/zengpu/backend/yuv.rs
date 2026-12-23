//! YUV pictures. One in memory gets an R8 texture for all three planes, U and V side by side under
//! Y. One the GPU decoded has a texture for Y and one for U and V.

use aurea_foundation::{AureaError, AureaResult};
use aurea_video::{Plane, YuvColors, YuvWeights};
use zengpu::{
    Format, GpuDevice, Scalar, TexDim, TextureDesc, TextureHandle, TextureRegion, TextureUsage,
    TextureWrite,
};

use super::{ZenGpuBackend, gpu_err};
use crate::yuv::YuvImage;

/// Set in the slot of a YUV texture, which another pipeline draws.
pub(super) const YUV_BIT: u32 = 1 << 30;

/// How a YUV picture is drawn, besides its slot.
#[derive(Clone, Copy)]
pub(super) struct YuvLook {
    /// The slot of its chroma, the picture's own when all is in one texture.
    pub(super) chroma: u32,
    colors: YuvColors,
}

impl YuvLook {
    /// The factors to RGB, as the shader takes them.
    pub(super) fn scalars(self) -> [Scalar; 6] {
        let YuvWeights {
            black,
            luma,
            red_v,
            green_u,
            green_v,
            blue_u,
            ..
        } = self.colors.weights();
        [black, luma, red_v, green_u, green_v, blue_u].map(Scalar::F32)
    }
}

impl ZenGpuBackend {
    pub(super) fn find_device_yuv(&mut self, image: &YuvImage) -> Option<u32> {
        let [slot, chroma] = image.device_picture()?.slots_on(&self.context)?;
        let colors = image.colors();
        self.yuv_looks.insert(slot, YuvLook { chroma, colors });
        Some(slot | YUV_BIT)
    }

    pub(super) fn make_yuv(&mut self, image: &YuvImage) -> AureaResult<u32> {
        let size = image.size();
        let texture = self
            .context
            .device()
            .create_texture(TextureDesc {
                width: size.width.div_ceil(2) * 2,
                height: size.height + size.height.div_ceil(2),
                depth: 1,
                format: Format::R8Unorm,
                usage: TextureUsage::SAMPLED | TextureUsage::TRANSFER_DST,
                samples: 1,
                dimension: TexDim::D2,
                mip_levels: 1,
                array_layers: 1,
            })
            .map_err(gpu_err)?;
        let slot = self
            .fill_yuv(texture, image)
            .ok()
            .and_then(|()| self.context.device().bind_texture(texture, self.sampler));
        let Some(slot) = slot else {
            self.context.destroy_image(texture);
            return Err(AureaError::RenderingFailed);
        };
        self.slot_textures.insert(slot, texture);
        self.look_plain(slot, image);
        Ok(slot | YUV_BIT)
    }

    fn look_plain(&mut self, slot: u32, image: &YuvImage) {
        let colors = image.colors();
        let look = YuvLook {
            chroma: slot,
            colors,
        };
        self.yuv_looks.insert(slot, look);
    }

    pub(super) fn replace_yuv(&mut self, slot: u32, image: &YuvImage) -> AureaResult<()> {
        let slot = slot & !YUV_BIT;
        self.look_plain(slot, image);
        let texture = self.slot_textures.get(&slot);
        self.fill_yuv(*texture.ok_or(AureaError::RenderingFailed)?, image)
    }

    fn fill_yuv(&self, texture: TextureHandle, image: &YuvImage) -> AureaResult<()> {
        let frame = image.frame()?;
        let (width, height) = (frame.width(), frame.height());
        let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
        let half = |x| TextureRegion::rect(x, height, half_width, half_height);
        let writes = [
            plane_write(texture, frame.y(), TextureRegion::rect(0, 0, width, height))?,
            plane_write(texture, frame.u(), half(0))?,
            plane_write(texture, frame.v(), half(half_width))?,
        ];
        self.context.collect_uploads().map_err(gpu_err)?;
        self.context
            .queue_writes([texture], &writes)
            .map_err(gpu_err)
    }
}

fn plane_write(
    texture: TextureHandle,
    plane: Plane<'_>,
    region: TextureRegion,
) -> AureaResult<TextureWrite<'_>> {
    Ok(TextureWrite {
        texture,
        region,
        data: plane.data,
        bytes_per_row: u32::try_from(plane.stride).map_err(|_| AureaError::RenderingFailed)?,
    })
}
