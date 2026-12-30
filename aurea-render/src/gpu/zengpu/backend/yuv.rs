//! YUV pictures. One in memory gets an R8 texture for all three planes, U and V side by side under
//! Y. One the GPU decoded has a texture for Y and one for U and V.

use aurea_foundation::{AureaError, AureaResult};
use aurea_video::gpu::is_smooth;
use aurea_video::{YuvColors, YuvTransfer, YuvWeights};
use zengpu::hal::{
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
    /// Whether samples have 16 bits.
    deep: bool,
}

impl YuvLook {
    /// The factors to RGB, as the shader takes them, and the kind of HDR.
    pub(super) fn scalars(self) -> [Scalar; 8] {
        let weights = if self.deep {
            self.colors.deep_weights()
        } else {
            self.colors.weights()
        };
        let YuvWeights {
            black,
            luma,
            red_v,
            green_u,
            green_v,
            blue_u,
            grey,
            ..
        } = weights;
        let hdr = match self.colors.transfer {
            YuvTransfer::Pq => 1,
            YuvTransfer::Hlg => 2,
            _ => 0,
        };
        let [a, b, c, d, e, f, g] =
            [black, luma, red_v, green_u, green_v, blue_u, grey].map(Scalar::F32);
        [a, b, c, d, e, f, g, Scalar::U32(hdr)]
    }
}

impl ZenGpuBackend {
    pub(super) fn find_device_yuv(&mut self, image: &YuvImage) -> Option<u32> {
        let [slot, chroma] = image.gpu_picture()?.slots_on(&*self.context)?;
        let look = YuvLook {
            chroma,
            colors: image.colors(),
            deep: image.is_deep(),
        };
        self.yuv_looks.insert(slot, look);
        Some(slot | YUV_BIT)
    }

    /// Whether `image` is drawn with all bits of its samples.
    fn draws_deep(&self, image: &YuvImage) -> bool {
        image.is_deep() && is_smooth(self.context.device(), Format::R16Unorm)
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
                format: if self.draws_deep(image) {
                    Format::R16Unorm
                } else {
                    Format::R8Unorm
                },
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
        let look = YuvLook {
            chroma: slot,
            colors: image.colors(),
            deep: self.draws_deep(image),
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
        let planes = [frame.y(), frame.u(), frame.v()];
        // the high bytes alone are the samples of 8 bits
        let cut = frame.is_deep() && !self.draws_deep(image);
        let high = planes.map(|plane| {
            let bytes = plane.data.iter().skip(1).step_by(2);
            bytes.take_while(|_| cut).copied().collect::<Vec<u8>>()
        });
        let regions = [
            TextureRegion::rect(0, 0, width, height),
            half(0),
            half(half_width),
        ];
        let mut writes = Vec::with_capacity(planes.len());
        for ((plane, high), region) in planes.iter().zip(&high).zip(regions) {
            let (data, stride) = if cut {
                (&high[..], plane.stride / 2)
            } else {
                (plane.data, plane.stride)
            };
            writes.push(TextureWrite {
                texture,
                region,
                data,
                bytes_per_row: u32::try_from(stride).map_err(|_| AureaError::RenderingFailed)?,
            });
        }
        self.context.collect_uploads().map_err(gpu_err)?;
        self.context
            .queue_writes([texture], &writes)
            .map_err(gpu_err)
    }
}
