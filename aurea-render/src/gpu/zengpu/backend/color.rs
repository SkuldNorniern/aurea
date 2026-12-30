//! A texture frames are drawn into and sampled from.

use std::sync::Arc;

use super::context::ZenGpuContext;
use super::gpu_err;
use aurea_foundation::{AureaError, AureaResult};
use zengpu::hal::{
    Format, GpuDevice, SamplerHandle, Target, TexDim, TextureDesc, TextureHandle, TextureUsage,
};

/// Holds the context, so the device outlives it.
pub(super) struct ColorTexture {
    context: Arc<ZenGpuContext>,
    texture: TextureHandle,
    format: Format,
    size: (u32, u32),
}

impl ColorTexture {
    pub(super) fn new(
        context: &Arc<ZenGpuContext>,
        format: Format,
        (width, height): (u32, u32),
    ) -> AureaResult<Self> {
        let size = (width.max(1), height.max(1));
        let texture = context
            .device()
            .create_texture(TextureDesc {
                width: size.0,
                height: size.1,
                depth: 1,
                format,
                usage: TextureUsage::SAMPLED
                    | TextureUsage::RENDER_TARGET
                    | TextureUsage::TRANSFER_SRC,
                samples: 1,
                dimension: TexDim::D2,
                mip_levels: 1,
                array_layers: 1,
            })
            .map_err(gpu_err)?;
        Ok(Self {
            context: Arc::clone(context),
            texture,
            format,
            size,
        })
    }

    pub(super) fn format(&self) -> Format {
        self.format
    }

    pub(super) fn extent(&self) -> (u32, u32) {
        self.size
    }

    pub(super) fn handle(&self) -> TextureHandle {
        self.texture
    }

    pub(super) fn target(&self) -> Target {
        self.texture.into()
    }

    /// The slot shaders sample it at.
    pub(super) fn bind(&self, sampler: SamplerHandle) -> AureaResult<u32> {
        self.context
            .device()
            .bind_texture(self.texture, sampler)
            .ok_or(AureaError::RenderingFailed)
    }
}

impl Drop for ColorTexture {
    fn drop(&mut self) {
        self.context.device().destroy_texture(self.texture);
    }
}
