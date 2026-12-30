//! The ZenGPU device side of the GPU renderer, and the contexts, images and renderers around it.

mod backdrop;
mod context;
mod image;
mod mip;
mod present;
mod record;
mod renderer;
mod target;
mod tiles;
mod video;
mod yuv;

use aurea_foundation::opaque_debug;
pub use context::{GpuChoice, GpuInfo, PreparedPipelines, ZenGpuContext};
pub use image::ZenGpuImage;
pub use renderer::ZenGpuRenderer;
pub(crate) use video::DevicePicture;
pub use video::ZenGpuVideoDecoder;

use std::collections::HashMap;
use std::mem::{self, size_of, size_of_val};
use std::slice::from_raw_parts;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use aurea_foundation::{AureaError, AureaResult};
use zengpu::hal::{
    Format, GpuDevice, GpuError, GraphicsDevice, SamplerHandle, Surface, SurfaceError,
    TextureHandle,
};
use zengpu::native::{NativeDevice, NativeOffscreenTarget};

use self::backdrop::BackdropTargets;
use self::context::SharedPipelines;
use self::image::write_page;
use self::mip::{Mips, mip_levels, upload_levels};
use self::present::CpuFrame;
use self::target::{Offscreen, Target, offscreen_format};
use self::tiles::{TILE_BIT, Tiles};
use self::yuv::{YUV_BIT, YuvLook};
use super::buffer::GrowableBuffer;
use super::clips::ClipMasks;
use super::pipelines::{GradientInstance, ImageInstance, TextInstance};
use super::surface::{set_format, set_present_mode, window_format};
use crate::capabilities::GpuFeatures;
use crate::gpu::backend::full_frame_plan;
use crate::gpu::batch::{RectInstance, ShapeInstance};
use crate::gpu::{FramePlan, Gpu2dBackend, PixelFormat};
use crate::memory::smaller_buffer;
use crate::renderer::{FrameOutcome, FrameWaker};
use crate::types::{GpuTexture, PresentMode};
use crate::yuv::YuvImage;
use aurea_raster::raster::blend::BlendSpace;

const _: () = assert!(size_of::<RectInstance>() == size_of::<super::pipelines::RectInstance>());
const _: () = assert!(size_of::<ShapeInstance>() == size_of::<super::pipelines::ShapeInstance>());

/// The device side of a [`ZenGpuRenderer`]. Build the renderer, not this.
pub struct ZenGpuBackend {
    clip_masks: ClipMasks,
    target: Target,
    context: Arc<ZenGpuContext>,
    pipelines: Arc<SharedPipelines>,
    sampler: SamplerHandle,
    rect_buf: GrowableBuffer,
    shape_buf: GrowableBuffer,
    gradient_buf: GrowableBuffer,
    image_buf: GrowableBuffer,
    text_buf: GrowableBuffer,
    gradient_instances: Vec<GradientInstance>,
    image_instances: Vec<ImageInstance>,
    text_instances: Vec<TextInstance>,
    slot_textures: HashMap<u32, TextureHandle>,
    /// How the pictures at slots with [`YUV_BIT`] are drawn.
    yuv_looks: HashMap<u32, YuvLook>,
    /// Images drawn from array layers, named by slots with [`TILE_BIT`] set.
    tiles: Tiles,
    cpu_frame: Option<CpuFrame>,
    backdrop_targets: Option<BackdropTargets>,
    /// Per backdrop this frame: the slot its result is in.
    backdrop_slots: Vec<u32>,
    /// Where backdrops start in the image instances.
    backdrop_base: u32,
    /// A window's last frame, kept for the next to redraw only its damage, then copied out.
    kept: Option<(NativeOffscreenTarget, u32)>,
    /// The frame size the kept texture holds, which is smaller than the texture, padded to blocks.
    kept_size: (u32, u32),
    /// Whether the kept frame, or an offscreen target, holds the last frame drawn.
    kept_valid: bool,
    /// How the window waits for the display, kept for remaking its swap chain.
    wait: PresentMode,
    /// Draw calls the last frame recorded.
    draw_runs: AtomicU32,
    /// Kept alive here: the context holds it weakly.
    waker: Option<FrameWaker>,
    /// The context's landings this renderer has drawn.
    seen_landings: u64,
}

impl ZenGpuBackend {
    /// Draw calls the last frame recorded, one per stretch of draws that share a kind, texture
    /// and clip.
    pub fn draw_runs(&self) -> u32 {
        self.draw_runs.load(Ordering::Relaxed)
    }

    /// Textures this renderer holds on the device for images and mask pages, tile arrays
    /// included.
    pub fn device_textures(&self) -> usize {
        self.slot_textures.len() + self.tiles.counts().0
    }

    /// Images drawn from array layers instead of textures of their own.
    pub fn tile_count(&self) -> usize {
        self.tiles.counts().1
    }

    fn release_buffers(&mut self, device: &NativeDevice) {
        self.rect_buf.destroy(device);
        self.shape_buf.destroy(device);
        self.gradient_buf.destroy(device);
        self.image_buf.destroy(device);
        self.text_buf.destroy(device);
    }
}

impl Gpu2dBackend for ZenGpuBackend {
    fn begin_frame(&mut self) -> AureaResult<()> {
        self.context.poll_uploads().map(|_| ())
    }

    fn wants_frame(&self) -> bool {
        self.context.wants_frame()
    }

    fn set_waker(&mut self, waker: FrameWaker) {
        self.context.wakers.add(&waker);
        self.waker = Some(waker);
    }

    fn take_landed(&mut self) -> bool {
        let now = self.context.landings.load(Ordering::Acquire);
        mem::replace(&mut self.seen_landings, now) != now
    }

    fn set_present_mode(&mut self, mode: PresentMode) -> AureaResult<()> {
        self.wait = mode;
        match &self.target {
            Target::Window(surface) => set_present_mode(surface, mode).map_err(gpu_err),
            Target::Offscreen(_) => Ok(()),
        }
    }

    fn set_blend_space(&mut self, space: BlendSpace) -> AureaResult<bool> {
        let (wanted, current) = match &self.target {
            Target::Window(surface) => (window_format(space), surface.format()),
            Target::Offscreen(o) => (offscreen_format(space), o.target.format()),
        };
        if wanted == current {
            return Ok(false);
        }
        let context = Arc::clone(&self.context);
        let device = context.device();
        device.wait_idle().map_err(gpu_err)?;
        let format = match &mut self.target {
            Target::Window(surface) => {
                set_format(surface, wanted, self.wait).map_err(gpu_err)?;
                surface.format()
            }
            Target::Offscreen(o) => {
                let (w, h) = o.target.extent();
                o.release(device);
                let target = NativeOffscreenTarget::new(device, wanted, w, h).map_err(gpu_err)?;
                *o = Offscreen::new(target);
                wanted
            }
        };
        self.pipelines = context.shared_pipelines(format)?;
        self.backdrop_targets = None;
        self.kept = None;
        self.kept_valid = false;
        Ok(true)
    }

    fn trim_memory(&mut self) {
        let context = Arc::clone(&self.context);
        let device = context.device();
        self.clip_masks.trim(device);
        self.trim_tiles();
        self.release_buffers(device);
        self.gradient_instances = Vec::new();
        self.image_instances = Vec::new();
        self.text_instances = Vec::new();
        if let Some(frame) = self.cpu_frame.take() {
            self.evict_image(frame.slot);
        }
        self.backdrop_targets = None;
        self.backdrop_slots = Vec::new();
        self.kept = None;
        self.kept_valid = false;
    }

    fn kept_frame(&self, width: u32, height: u32) -> bool {
        self.kept_valid
            && match &self.target {
                Target::Window(_) => self.kept.is_some() && self.kept_size == (width, height),
                Target::Offscreen(offscreen) => offscreen.target.extent() == (width, height),
            }
    }

    fn resize(&mut self, physical_width: u32, physical_height: u32) -> AureaResult<()> {
        self.kept_valid = false;
        match &mut self.target {
            Target::Window(surface) => surface
                .resize(physical_width, physical_height)
                .map_err(gpu_err),
            Target::Offscreen(offscreen) => {
                let size = (physical_width.max(1), physical_height.max(1));
                if offscreen.target.extent() == size {
                    return Ok(());
                }
                offscreen
                    .target
                    .resize(self.context.device(), size.0, size.1)
                    .map_err(gpu_err)
            }
        }
    }

    fn frame_pixels(&self) -> Option<(&[u32], u32, u32)> {
        let Target::Offscreen(offscreen) = &self.target else {
            return None;
        };
        let (width, height) = offscreen.target.extent();
        let full = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
        (offscreen.pixels.len() == full).then_some((offscreen.pixels.as_slice(), width, height))
    }

    fn upload_image(&mut self, width: u32, height: u32, rgba: &[u8]) -> AureaResult<u32> {
        self.upload(width, height, rgba, 1, PixelFormat::Rgba8)
    }

    fn upload_image_mipmapped(&mut self, width: u32, height: u32, rgba: &[u8]) -> AureaResult<u32> {
        self.upload(
            width,
            height,
            rgba,
            mip_levels(width, height),
            PixelFormat::Rgba8,
        )
    }

    fn upload_images_mipmapped(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        self.upload_mipmapped(images)
    }

    fn upload_images(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        self.upload_plain(images, false)
    }

    fn upload_masks(&mut self, masks: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        self.upload_plain(masks, true)
    }

    fn pools_tiles(&self, width: u32, height: u32) -> bool {
        self.tile_class(width, height)
    }

    fn upload_tiles(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        self.upload_into_tiles(images, false)
    }

    fn pools_mipmapped_tiles(&self, width: u32, height: u32) -> bool {
        self.tile_class_mipmapped(width, height)
    }

    fn upload_tiles_mipmapped(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        self.upload_into_tiles(images, true)
    }

    fn create_mask_page(&mut self, size: u32, mono: bool) -> AureaResult<Option<u32>> {
        if !self
            .context
            .device()
            .capabilities()
            .transfers
            .texture_region_write
        {
            return Ok(None);
        }
        let texel = if mono { 1 } else { 4 };
        let blank = vec![0u8; size as usize * size as usize * texel];
        let slots = self.upload_plain(&[(size, size, &blank)], mono)?;
        Ok(slots.first().copied())
    }

    fn write_mask_page(
        &mut self,
        slot: u32,
        writes: &[(u32, u32, u32, u32, &[u8])],
    ) -> AureaResult<()> {
        let texture = *self
            .slot_textures
            .get(&slot)
            .ok_or(AureaError::RenderingFailed)?;
        write_page(&self.context, texture, writes)
    }

    fn draws_yuv(&self) -> bool {
        let transfers = self.context.device().capabilities().transfers;
        transfers.texture_region_write
    }

    fn device_yuv(&mut self, image: &YuvImage) -> Option<u32> {
        self.find_device_yuv(image)
    }

    fn create_yuv(&mut self, image: &YuvImage) -> AureaResult<u32> {
        self.make_yuv(image)
    }

    fn write_yuv(&mut self, slot: u32, image: &YuvImage) -> AureaResult<()> {
        self.replace_yuv(slot, image)
    }

    fn evict_image(&mut self, shader_slot: u32) {
        if shader_slot & TILE_BIT != 0 {
            self.evict_tile(shader_slot);
        } else if let Some(texture) = self.slot_textures.remove(&(shader_slot & !YUV_BIT)) {
            self.context.destroy_image(texture);
        }
    }

    fn bind_texture(&mut self, texture: GpuTexture) -> AureaResult<u32> {
        self.context
            .device()
            .bind_texture(texture.zengpu(), self.sampler)
            .ok_or(AureaError::RenderingFailed)
    }

    fn features(&self) -> GpuFeatures {
        GpuFeatures {
            textures: true,
            gradients: true,
            images: true,
            text: true,
            clips: true,
            path_clips: self.context.device().capabilities().compute
                && self
                    .context
                    .device()
                    .format_caps(Format::Rgba8Unorm)
                    .storage,
            rounded_rects: true,
            stroked_circles: true,
            backdrops: true,
            blend_modes: true,
            ..GpuFeatures::NONE
        }
    }

    fn supports_dual_source(&self) -> bool {
        self.context.device().supports_dual_source_blending()
    }

    fn accepts_pixel_format(&self, format: PixelFormat) -> bool {
        matches!(format, PixelFormat::Rgba8 | PixelFormat::Bgra8)
    }

    fn present_pixels(
        &mut self,
        pixels: &[u8],
        format: PixelFormat,
        width: u32,
        height: u32,
    ) -> AureaResult<FrameOutcome> {
        self.kept_valid = false;
        let reuse = self
            .cpu_frame
            .as_ref()
            .filter(|f| f.width == width && f.height == height && f.format == format)
            .map(|f| f.slot);
        let slot = match reuse {
            Some(slot) => {
                let texture = self
                    .slot_textures
                    .get(&slot)
                    .copied()
                    .ok_or(AureaError::RenderingFailed)?;
                upload_levels(&self.context, texture, width, height, pixels, 1, Mips::Cpu)
                    .map_err(gpu_err)?;
                slot
            }
            None => {
                if let Some(old) = self.cpu_frame.take() {
                    self.evict_image(old.slot);
                }
                let slot = self.upload(width, height, pixels, 1, format)?;
                self.cpu_frame = Some(CpuFrame {
                    slot,
                    width,
                    height,
                    format,
                });
                slot
            }
        };
        let mut plan = FramePlan::new();
        full_frame_plan(&mut plan, width, height, slot);
        self.present_frame(&plan, &[], &[])
    }

    fn present_frame(
        &mut self,
        plan: &FramePlan,
        rects: &[RectInstance],
        shapes: &[ShapeInstance],
    ) -> AureaResult<FrameOutcome> {
        self.draw_frame(plan, rects, shapes)
    }
}

impl Drop for ZenGpuBackend {
    fn drop(&mut self) {
        let context = Arc::clone(&self.context);
        let device = context.device();
        let _ = device.wait_idle();
        self.clip_masks.destroy(device);
        if let Target::Offscreen(offscreen) = &mut self.target {
            offscreen.release(device);
        }
        // before the context, which may hold the last reference to the device
        self.backdrop_targets = None;
        self.kept = None;
        for (_, texture) in self.slot_textures.drain() {
            self.context.destroy_image(texture);
        }
        self.destroy_tiles();
        self.release_buffers(device);
        device.destroy_sampler(self.sampler);
    }
}

fn gpu_err(e: GpuError) -> AureaError {
    match e {
        // a lost surface never comes back either: the renderer is made anew, on the same device
        GpuError::DeviceLost | GpuError::Surface(SurfaceError::Lost) => AureaError::DeviceLost,
        e => {
            log::error!("[zengpu] GPU error: {e:?}");
            AureaError::ElementOperationFailed
        }
    }
}

/// Empties `items` for refilling with `needed` entries, shrinking it first if it holds far more.
fn reset_vec<T>(items: &mut Vec<T>, needed: usize) {
    if let Some(compact) = smaller_buffer(items.capacity(), needed) {
        *items = compact;
    }
    items.clear();
}

pub(super) fn as_bytes<T: Copy>(slice: &[T]) -> &[u8] {
    unsafe { from_raw_parts(slice.as_ptr() as *const u8, size_of_val(slice)) }
}

opaque_debug! {
    [] ZenGpuBackend, "ZenGpuBackend" { context }
}
