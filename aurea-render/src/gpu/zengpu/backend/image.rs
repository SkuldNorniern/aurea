//! Images on a ZenGPU context: their textures, plain batch uploads and updates.

use super::gpu_err;
use std::sync::Arc;

use aurea_foundation::{AureaError, AureaResult};
use zengpu::Submission;
use zengpu::{
    Format, GpuDevice, GpuError, PipelineHandle, TexDim, TextureDesc, TextureHandle, TextureRegion,
    TextureUsage, TextureWrite,
};

use super::ZenGpuBackend;
use super::context::{PendingMip, SharedWork, ZenGpuContext, locked, track_upload};
use super::mip::{MipJob, Mips, mip_levels, upload_levels, upload_levels_batch};
use crate::gpu::PixelFormat;
use crate::gpu::backend::Gpu2dBackend;
use crate::gpu::batch::valid_rgba_image;
use crate::types::{GpuTexture, Image};

/// An image on a [`ZenGpuContext`]. Draw it with [`texture`](Self::texture). Its pixels can be
/// changed with [`update`](Self::update).
pub struct ZenGpuImage {
    pub(super) context: Arc<ZenGpuContext>,
    pub(super) texture: GpuTexture,
    pub(super) levels: u32,
    pub(super) mips: Mips,
}

impl ZenGpuImage {
    /// Whether the last upload has completed. Drawing immediately after submission
    /// is valid on the context's ordered queue; callers need not wait for this.
    pub fn upload_complete(&self) -> AureaResult<bool> {
        self.context.poll_uploads()?;
        Ok(!locked(&self.context.mip_jobs).contains_key(&self.texture.zengpu()))
    }

    /// The context this image lives on. After the canvas replaces its context the image is gone
    /// with the old one: draws of it are skipped until it is uploaded again.
    pub fn context(&self) -> &Arc<ZenGpuContext> {
        &self.context
    }

    /// The texture to draw, as an app texture.
    pub fn texture(&self) -> GpuTexture {
        self.texture
    }

    /// Replaces the pixels with `image`, and rebuilds its mips. `image` must be the same size as
    /// this one, and its pixels RGBA8.
    pub fn update(&mut self, image: &Image) -> AureaResult<()> {
        if image.width != self.texture.width
            || image.height != self.texture.height
            || !valid_rgba_image(image.width, image.height, &image.data)
        {
            return Err(AureaError::RenderingFailed);
        }
        let texture = self.texture.zengpu();
        upload_levels(
            &self.context,
            texture,
            image.width,
            image.height,
            &image.data,
            self.levels,
            self.mips,
        )
        .map_err(gpu_err)
    }
}

impl Drop for ZenGpuImage {
    fn drop(&mut self) {
        self.context.destroy_image(self.texture.zengpu());
    }
}

pub(super) fn make_image_texture(
    context: &ZenGpuContext,
    width: u32,
    height: u32,
    rgba: &[u8],
    levels: u32,
    format: Format,
    mips: Mips,
) -> AureaResult<TextureHandle> {
    let device = context.device();
    if !valid_rgba_image(width, height, rgba) {
        return Err(AureaError::RenderingFailed);
    }
    let mut usage = TextureUsage::SAMPLED | TextureUsage::TRANSFER_DST;
    if levels > 1 {
        usage |= TextureUsage::TRANSFER_SRC;
    }
    if matches!(mips, Mips::Gpu(_)) {
        usage |= TextureUsage::STORAGE;
    }
    let texture = device
        .create_texture(TextureDesc {
            width,
            height,
            depth: 1,
            format,
            usage,
            samples: 1,
            dimension: TexDim::D2,
            mip_levels: levels,
            array_layers: 1,
        })
        .map_err(gpu_err)?;
    let filled = upload_levels(context, texture, width, height, rgba, levels, mips);
    if let Err(e) = filled {
        context.destroy_image(texture);
        return Err(gpu_err(e));
    }
    Ok(texture)
}

/// One plain RGBA8 texture per image, all filled by one device write. On failure, the
/// textures made so far are destroyed.
/// One texture per image, RGBA8, or R8 for `mono` coverage masks of one byte a pixel.
pub(super) fn make_plain_textures(
    context: &ZenGpuContext,
    images: &[(u32, u32, &[u8])],
    mono: bool,
) -> AureaResult<Vec<TextureHandle>> {
    let sized = |width: u32, height: u32, data: &[u8]| {
        if mono {
            width > 0 && height > 0 && data.len() == width as usize * height as usize
        } else {
            valid_rgba_image(width, height, data)
        }
    };
    if images
        .iter()
        .any(|&(width, height, data)| !sized(width, height, data))
    {
        return Err(AureaError::RenderingFailed);
    }
    context.collect_uploads().map_err(gpu_err)?;
    let mut textures = Vec::with_capacity(images.len());
    let work = fill_plain_textures(context, images, mono, &mut textures);
    match work {
        Ok(work) => {
            // The lock covers only the bookkeeping, not the write.
            let mut jobs = locked(&context.mip_jobs);
            for &texture in &textures {
                let shared = PendingMip::new(Box::new(SharedWork(Arc::clone(&work))));
                track_upload(&mut jobs, texture, shared);
            }
            Ok(textures)
        }
        Err(e) => {
            for texture in textures {
                context.destroy_image(texture);
            }
            Err(gpu_err(e))
        }
    }
}

fn fill_plain_textures(
    context: &ZenGpuContext,
    images: &[(u32, u32, &[u8])],
    mono: bool,
    textures: &mut Vec<TextureHandle>,
) -> Result<Arc<Submission>, GpuError> {
    let device = context.device();
    let (format, texel) = if mono {
        (Format::R8Unorm, 1)
    } else {
        (Format::Rgba8Unorm, 4)
    };
    for &(width, height, _) in images {
        textures.push(device.create_texture(TextureDesc {
            width,
            height,
            depth: 1,
            format,
            usage: TextureUsage::SAMPLED | TextureUsage::TRANSFER_DST,
            samples: 1,
            dimension: TexDim::D2,
            mip_levels: 1,
            array_layers: 1,
        })?);
    }
    let writes: Vec<TextureWrite<'_>> = images
        .iter()
        .zip(textures.iter())
        .map(|(&(width, height, data), &texture)| TextureWrite {
            texture,
            region: TextureRegion::rect(0, 0, width, height),
            data,
            bytes_per_row: width * texel,
        })
        .collect();
    Ok(Arc::new(device.write_textures(&writes)?))
}

/// Writes masks into the page `texture`, each `(x, y, width, height, bytes)` in its format, in one
/// submission.
pub(super) fn write_page(
    context: &ZenGpuContext,
    texture: TextureHandle,
    writes: &[(u32, u32, u32, u32, &[u8])],
) -> AureaResult<()> {
    if writes.is_empty() {
        return Ok(());
    }
    context.collect_uploads().map_err(gpu_err)?;
    let device = context.device();
    let region_writes: Vec<TextureWrite<'_>> = writes
        .iter()
        .map(|&(x, y, width, height, data)| TextureWrite {
            texture,
            region: TextureRegion::rect(x, y, width, height),
            data,
            bytes_per_row: u32::try_from(data.len() / height.max(1) as usize).unwrap_or(0),
        })
        .collect();
    let work = device.write_textures(&region_writes).map_err(gpu_err)?;
    let mut jobs = locked(&context.mip_jobs);
    let shared = PendingMip::new(Box::new(SharedWork(Arc::new(work))));
    track_upload(&mut jobs, texture, shared);
    Ok(())
}

pub(super) fn texture_format(format: PixelFormat) -> Format {
    match format {
        PixelFormat::Rgba8 => Format::Rgba8Unorm,
        PixelFormat::Bgra8 => Format::Bgra8Unorm,
    }
}

impl ZenGpuBackend {
    /// Uploads `images` in one submission and binds each, RGBA8 or `mono` R8 masks.
    pub(super) fn upload_plain(
        &mut self,
        images: &[(u32, u32, &[u8])],
        mono: bool,
    ) -> AureaResult<Vec<u32>> {
        if images.is_empty() {
            return Ok(Vec::new());
        }
        let textures = make_plain_textures(&self.context, images, mono)?;
        let device = self.context.device();
        let sampler = self.sampler;
        let bound: Option<Vec<u32>> = textures
            .iter()
            .map(|&texture| device.bind_texture(texture, sampler))
            .collect();
        let Some(slots) = bound else {
            // Destroying a texture also clears its bindless slot.
            for texture in textures {
                self.context.destroy_image(texture);
            }
            return Err(AureaError::RenderingFailed);
        };
        for (&slot, &texture) in slots.iter().zip(&textures) {
            self.slot_textures.insert(slot, texture);
        }
        Ok(slots)
    }

    /// Uploads `images` with mip chains. Those the GPU can mip go up as one write and one batch,
    /// the rest one by one. On error, nothing uploaded is left behind.
    pub(super) fn upload_mipmapped(
        &mut self,
        images: &[(u32, u32, &[u8])],
    ) -> AureaResult<Vec<u32>> {
        let device = self.context.device();
        let regions = device.capabilities().transfers.texture_region_write;
        let mut slots: Vec<Option<u32>> = vec![None; images.len()];
        let mut batch = Vec::new();
        let mut pipeline = None;
        for (i, &(width, height, rgba)) in images.iter().enumerate() {
            let levels = mip_levels(width, height);
            let mips = self.context.mip_path(Format::Rgba8Unorm, levels);
            if let (true, true, Mips::Gpu(p)) =
                (regions, valid_rgba_image(width, height, rgba), mips)
            {
                pipeline = Some(p);
                batch.push((i, width, height, rgba, levels));
                continue;
            }
            match self.upload(width, height, rgba, levels, PixelFormat::Rgba8) {
                Ok(slot) => slots[i] = Some(slot),
                Err(e) => {
                    self.evict_all(slots);
                    return Err(e);
                }
            }
        }
        if let Some(pipeline) = pipeline {
            match self.upload_gpu_mipped(pipeline, &batch) {
                Ok(made) => {
                    for (&(i, ..), slot) in batch.iter().zip(made) {
                        slots[i] = Some(slot);
                    }
                }
                Err(e) => {
                    self.evict_all(slots);
                    return Err(e);
                }
            }
        }
        slots
            .into_iter()
            .collect::<Option<Vec<u32>>>()
            .ok_or(AureaError::RenderingFailed)
    }

    fn evict_all(&mut self, slots: Vec<Option<u32>>) {
        for slot in slots.into_iter().flatten() {
            self.evict_image(slot);
        }
    }

    /// The textures of `batch`, `(index, width, height, rgba, levels)`, mipped on the GPU together.
    fn upload_gpu_mipped(
        &mut self,
        pipeline: PipelineHandle,
        batch: &[(usize, u32, u32, &[u8], u32)],
    ) -> AureaResult<Vec<u32>> {
        let device = self.context.device();
        let mut textures: Vec<TextureHandle> = Vec::with_capacity(batch.len());
        let usage = TextureUsage::SAMPLED
            | TextureUsage::TRANSFER_DST
            | TextureUsage::TRANSFER_SRC
            | TextureUsage::STORAGE;
        for &(_, width, height, _, levels) in batch {
            let made = device.create_texture(TextureDesc {
                width,
                height,
                depth: 1,
                format: Format::Rgba8Unorm,
                usage,
                samples: 1,
                dimension: TexDim::D2,
                mip_levels: levels,
                array_layers: 1,
            });
            match made {
                Ok(texture) => textures.push(texture),
                Err(e) => {
                    self.destroy_textures(textures);
                    return Err(gpu_err(e));
                }
            }
        }
        let jobs: Vec<MipJob<'_>> = batch
            .iter()
            .zip(&textures)
            .map(|(&(_, w, h, rgba, levels), &texture)| (texture, w, h, rgba, levels))
            .collect();
        if let Err(e) = upload_levels_batch(&self.context, pipeline, &jobs) {
            self.destroy_textures(textures);
            return Err(gpu_err(e));
        }
        let sampler = self.sampler;
        let bound: Option<Vec<u32>> = textures
            .iter()
            .map(|&texture| device.bind_texture(texture, sampler))
            .collect();
        let Some(slots) = bound else {
            self.destroy_textures(textures);
            return Err(AureaError::RenderingFailed);
        };
        for (&slot, &texture) in slots.iter().zip(&textures) {
            self.slot_textures.insert(slot, texture);
        }
        Ok(slots)
    }

    fn destroy_textures(&self, textures: Vec<TextureHandle>) {
        for texture in textures {
            self.context.destroy_image(texture);
        }
    }

    pub(super) fn upload(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u8],
        levels: u32,
        format: PixelFormat,
    ) -> AureaResult<u32> {
        let device = self.context.device();
        let format = texture_format(format);
        let mips = self.context.mip_path(format, levels);
        let texture =
            make_image_texture(&self.context, width, height, pixels, levels, format, mips)?;
        let Some(slot) = device.bind_texture(texture, self.sampler) else {
            self.context.destroy_image(texture);
            return Err(AureaError::RenderingFailed);
        };
        self.slot_textures.insert(slot, texture);
        Ok(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ZenGpuContext, ZenGpuRenderer};
    use super::*;
    use crate::renderer::FrameOutcome;
    use crate::renderer::Renderer;
    use crate::types::Sampling;
    use aurea_raster::geometry::rect::Rect;
    use std::sync::Arc;
    use zengpu::SamplerDesc;
    #[test]
    fn owned_shared_images_update_and_release_their_native_texture() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let image = Image::new(17, 9, vec![128; 17 * 9 * 4]);
        let mut owned = context
            .upload_image(&image, Sampling::Smooth)
            .expect("upload");
        assert_eq!(owned.levels, 5);
        owned.update(&image).expect("regenerate mips");
        assert!(owned.update(&Image::new(1, 1, vec![0; 4])).is_err());
        assert!(
            context
                .upload_image(&Image::new(17, 9, vec![0; 4]), Sampling::Smooth)
                .is_err()
        );
        let texture = owned.texture().zengpu();
        let sampler = context
            .device()
            .create_sampler(SamplerDesc::default())
            .expect("sampler");
        assert!(context.device().bind_texture(texture, sampler).is_some());
        drop(owned);
        context.device().wait_idle().expect("finish queued upload");
        context.poll_uploads().expect("retire dropped image");
        assert!(
            context.device().bind_texture(texture, sampler).is_none(),
            "owner releases the texture"
        );
        context.device().destroy_sampler(sampler);
    }

    #[test]
    fn a_batch_of_plain_images_draws_each_its_own() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), 30, 10, 1.0).unwrap();
        let images = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
            .map(|rgba: [u8; 4]| Image::new(2, 2, rgba.repeat(4)));
        {
            let mut ctx = gpu.begin_frame().unwrap();
            ctx.set_sampling(Sampling::Nearest).unwrap();
            for (i, image) in (0u8..).zip(&images) {
                let at = Rect::new(f32::from(i) * 10.0, 0.0, 10.0, 10.0);
                ctx.draw_image_rect(image, at).unwrap();
            }
        }
        assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
        let out = gpu.frame_output().expect("pixels");
        let bytes = out.bytes();
        let bgr = |x: usize| {
            let i = (5 * out.width as usize + x) * 4;
            [bytes[i], bytes[i + 1], bytes[i + 2]]
        };
        assert_eq!(bgr(5), [0, 0, 255]);
        assert_eq!(bgr(15), [0, 255, 0]);
        assert_eq!(bgr(25), [255, 0, 0]);
    }

    #[test]
    fn a_texture_of_another_device_is_skipped_until_uploaded_again() {
        use aurea_raster::paint::color::Color;
        let (Ok(old), Ok(current)) = (ZenGpuContext::new(), ZenGpuContext::new()) else {
            return;
        };
        let (old, current) = (Arc::new(old), Arc::new(current));
        let pixels = |rgba: [u8; 4]| Image::new(2, 2, rgba.repeat(4));
        let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(&current), 30, 10, 1.0).unwrap();
        let stale = old
            .upload_image(&pixels([0, 255, 0, 255]), Sampling::Nearest)
            .expect("upload");
        let live = current
            .upload_image(&pixels([255, 0, 0, 255]), Sampling::Nearest)
            .expect("upload");
        assert!(!Arc::ptr_eq(stale.context(), &current));
        let mut draw = |images: [&ZenGpuImage; 2]| {
            {
                let mut ctx = gpu.begin_frame().unwrap();
                ctx.clear(Color::rgb(10, 20, 30)).unwrap();
                for (i, image) in (0u8..).zip(images) {
                    let at = Rect::new(f32::from(i) * 10.0, 0.0, 10.0, 10.0);
                    ctx.draw_texture(image.texture(), Rect::new(0.0, 0.0, 1.0, 1.0), at)
                        .unwrap();
                }
            }
            assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
            let out = gpu.frame_output().expect("pixels");
            let bytes = out.bytes();
            let bgr = |x: usize| {
                let i = (5 * out.width as usize + x) * 4;
                [bytes[i], bytes[i + 1], bytes[i + 2]]
            };
            [bgr(5), bgr(15)]
        };
        // Both textures may share a table index: the stale one must not borrow the live slot.
        let clear = [30, 20, 10];
        assert_eq!(draw([&live, &stale]), [[0, 0, 255], clear]);
        assert_eq!(draw([&stale, &stale]), [clear, clear]);
        let again = current
            .upload_image(&pixels([0, 255, 0, 255]), Sampling::Nearest)
            .expect("upload");
        assert!(Arc::ptr_eq(again.context(), &current));
        assert_eq!(draw([&again, &live]), [[0, 255, 0], [0, 0, 255]]);
    }
}
