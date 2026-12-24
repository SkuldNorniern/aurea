//! The seam between the shared GPU 2D renderer ([`super::Gpu2dRenderer`]) and a device.

use alloc::vec::Vec;
use aurea_foundation::{AureaError, AureaResult};

use crate::capabilities::GpuFeatures;
use crate::gpu::batch::{DrawRef, RectInstance, ShapeInstance};
use crate::renderer::{FrameOutcome, FrameWaker};
use crate::types::{GpuTexture, PresentMode};
use crate::yuv::YuvImage;
use aurea_raster::paint::color::Color;
use aurea_raster::raster::blend::BlendSpace;

use super::frame_plan::{FramePlan, ImagePlanEntry};

/// Byte order of four-byte pixels handed to [`Gpu2dBackend::present_pixels`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Red, green, blue, alpha.
    Rgba8,
    /// Blue, green, red, alpha. The CPU rasterizer's order.
    Bgra8,
}

/// The plan that draws one `width` by `height` image covering the whole target.
pub(super) fn full_frame_plan(plan: &mut FramePlan, width: u32, height: u32, slot: u32) {
    plan.reset();
    plan.viewport_width = width;
    plan.viewport_height = height;
    // translucent pixels would blend over the last frame
    plan.clear = Some(Color::rgba(0, 0, 0, 0));
    #[allow(clippy::cast_precision_loss)]
    plan.images.push(ImagePlanEntry {
        affine: [0.0; 4],
        rect: [0.0, 0.0, width as f32, height as f32],
        uv: [0.0, 0.0, 1.0, 1.0],
        tint: [1.0; 4],
        sampling: [width as f32, height as f32, 0.0, 0.0],
        slot,
    });
    plan.order.push(DrawRef::Image(0));
    plan.clips.push(None);
}

/// The GPU calls a [`super::Gpu2dRenderer`] makes each frame. wgpu and ZenGPU implement it. Users
/// build one of those renderers instead of calling these.
///
/// An app may implement it for its own backend: a method added later comes with a default.
pub trait Gpu2dBackend {
    /// Recreates the surface or target for a new **physical** pixel size.
    fn resize(&mut self, physical_width: u32, physical_height: u32) -> AureaResult<()>;

    /// Runs at the start of each frame, before any upload.
    fn begin_frame(&mut self) -> AureaResult<()> {
        Ok(())
    }

    /// Whether background work finished that another frame would show.
    fn wants_frame(&self) -> bool {
        false
    }

    /// Whether the images changed since the last call, as when filtered mips land, so a frame
    /// drawing the same list still has new pixels to show. Called after
    /// [`begin_frame`](Self::begin_frame).
    fn take_landed(&mut self) -> bool {
        false
    }

    /// A call to make, from any thread, when background work finishes. The backend keeps it.
    fn set_waker(&mut self, waker: FrameWaker) {
        let _ = waker;
    }

    /// Releases rebuildable backend scratch between frames. Submitted work and
    /// the displayed target must remain valid; the next frame rebuilds on demand.
    fn trim_memory(&mut self) {}

    /// Upload RGBA8 pixel data to the GPU and return a shader-visible slot index for use in the
    /// fragment shader's bindless texture array.
    fn upload_image(&mut self, width: u32, height: u32, rgba: &[u8]) -> AureaResult<u32>;

    /// Like [`upload_image`](Self::upload_image), with a mip chain made on the device, for an image
    /// drawn with [`Sampling::Smooth`] smaller than it is.
    ///
    /// [`Sampling::Smooth`]: crate::Sampling::Smooth
    fn upload_image_mipmapped(&mut self, width: u32, height: u32, rgba: &[u8]) -> AureaResult<u32> {
        self.upload_image(width, height, rgba)
    }

    /// Several images as [`upload_image_mipmapped`](Self::upload_image_mipmapped) would, one
    /// `(width, height, rgba)` each, with their slots in order. A backend that can mip them
    /// together overrides this. On error, nothing uploaded is left behind.
    fn upload_images_mipmapped(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        let mut slots = Vec::with_capacity(images.len());
        for &(width, height, rgba) in images {
            match self.upload_image_mipmapped(width, height, rgba) {
                Ok(slot) => slots.push(slot),
                Err(e) => {
                    for slot in slots {
                        self.evict_image(slot);
                    }
                    return Err(e);
                }
            }
        }
        Ok(slots)
    }

    /// An empty `size` by `size` page that small masks are written into, R8 when `mono` and RGBA8
    /// otherwise, and its shader slot. `None`, the default, keeps each mask in a texture of its
    /// own. The page is freed with [`evict_image`](Self::evict_image).
    fn create_mask_page(&mut self, size: u32, mono: bool) -> AureaResult<Option<u32>> {
        let _ = (size, mono);
        Ok(None)
    }

    /// Writes masks into a page from [`create_mask_page`](Self::create_mask_page), each `(x, y,
    /// width, height, bytes)` in the page's format.
    fn write_mask_page(
        &mut self,
        slot: u32,
        writes: &[(u32, u32, u32, u32, &[u8])],
    ) -> AureaResult<()> {
        let _ = (slot, writes);
        Err(AureaError::RenderingFailed)
    }

    /// Whether the target still holds the last frame drawn with [`FramePlan::keep`] at this
    /// physical size, so a plan with a [`FramePlan::damage`] region can draw over it.
    fn kept_frame(&self, width: u32, height: u32) -> bool {
        let _ = (width, height);
        false
    }

    /// Upload one-channel coverage masks, `width * height` bytes each, as
    /// [`upload_images`](Self::upload_images) would. A backend without a one-channel texture gets
    /// them spread to RGBA.
    fn upload_masks(&mut self, masks: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        let spread: Vec<Vec<u8>> = masks
            .iter()
            .map(|&(_, _, mask)| mask.iter().flat_map(|&c| [c; 4]).collect())
            .collect();
        let images: Vec<(u32, u32, &[u8])> = masks
            .iter()
            .zip(&spread)
            .map(|(&(width, height, _), rgba)| (width, height, rgba.as_slice()))
            .collect();
        self.upload_images(&images)
    }

    /// Upload several RGBA8 images as [`upload_image`](Self::upload_image) would, one `(width,
    /// height, rgba)` each, and return their slots in order. A backend that can submit them
    /// together overrides this. On error, nothing uploaded is left behind.
    fn upload_images(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        let mut slots = Vec::with_capacity(images.len());
        for &(width, height, rgba) in images {
            match self.upload_image(width, height, rgba) {
                Ok(slot) => slots.push(slot),
                Err(e) => {
                    for slot in slots {
                        self.evict_image(slot);
                    }
                    return Err(e);
                }
            }
        }
        Ok(slots)
    }

    /// Whether an RGBA8 image of this size is drawn from a layer of a texture array that other
    /// images share, so [`upload_tiles`](Self::upload_tiles) takes it. False, the default, keeps
    /// each image in a texture of its own.
    fn pools_tiles(&self, width: u32, height: u32) -> bool {
        let _ = (width, height);
        false
    }

    /// Uploads RGBA8 images that [`pools_tiles`](Self::pools_tiles) accepts into array layers,
    /// without mips, and returns their slots in order. Only images drawn as images may go this
    /// way: other draws cannot sample a layer. On error, nothing uploaded is left behind.
    fn upload_tiles(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        let _ = images;
        Err(AureaError::RenderingFailed)
    }

    /// As [`pools_tiles`](Self::pools_tiles), for images drawn with mips. False, the default, makes
    /// each of those a texture of its own.
    fn pools_mipmapped_tiles(&self, width: u32, height: u32) -> bool {
        let _ = (width, height);
        false
    }

    /// As [`upload_tiles`](Self::upload_tiles), for images that
    /// [`pools_mipmapped_tiles`](Self::pools_mipmapped_tiles) accepts: each with its mip chain.
    fn upload_tiles_mipmapped(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
        let _ = images;
        Err(AureaError::RenderingFailed)
    }

    /// Whether YUV pictures are drawn as they are. False, the default, has them converted first.
    fn draws_yuv(&self) -> bool {
        false
    }

    /// The shader slot of a YUV picture whose samples are on the backend's device already.
    fn device_yuv(&mut self, image: &YuvImage) -> Option<u32> {
        let _ = image;
        None
    }

    /// Uploads a YUV picture and returns its shader slot, freed with
    /// [`evict_image`](Self::evict_image).
    fn create_yuv(&mut self, image: &YuvImage) -> AureaResult<u32> {
        let _ = image;
        Err(AureaError::RenderingFailed)
    }

    /// Replaces the picture at `slot`, from [`create_yuv`](Self::create_yuv), with one of the same
    /// size.
    fn write_yuv(&mut self, slot: u32, image: &YuvImage) -> AureaResult<()> {
        let _ = (slot, image);
        Err(AureaError::RenderingFailed)
    }

    /// Release the GPU texture at `shader_slot` (previously returned by
    /// [`upload_image`](Self::upload_image)).
    fn evict_image(&mut self, shader_slot: u32);

    /// The shader slot an app-made texture draws from. Errors when the backend cannot draw app
    /// textures.
    fn bind_texture(&mut self, texture: GpuTexture) -> AureaResult<u32> {
        let _ = texture;
        Err(AureaError::RenderingFailed)
    }

    /// The kinds of drawing this backend does itself.
    fn features(&self) -> GpuFeatures;

    /// Whether [`present_pixels`](Self::present_pixels) takes `format` as it is. A backend that
    /// returns false for [`PixelFormat::Bgra8`] gets RGBA8 instead.
    fn accepts_pixel_format(&self, format: PixelFormat) -> bool {
        format == PixelFormat::Rgba8
    }

    /// Presents `pixels` (tightly packed four-byte pixels in `format`, `width` x `height` physical
    /// pixels) as the whole frame: how a frame drawn on the CPU reaches this backend's surface.
    ///
    /// Only called with a format [`accepts_pixel_format`](Self::accepts_pixel_format) takes.
    fn present_pixels(
        &mut self,
        pixels: &[u8],
        format: PixelFormat,
        width: u32,
        height: u32,
    ) -> AureaResult<FrameOutcome> {
        debug_assert_eq!(
            format,
            PixelFormat::Rgba8,
            "backend takes only RGBA8 pixels"
        );
        let slot = self.upload_image(width, height, pixels)?;
        let mut plan = FramePlan::new();
        full_frame_plan(&mut plan, width, height, slot);
        let outcome = self.present_frame(&plan, &[], &[]);
        self.evict_image(slot);
        outcome
    }

    /// How a window target waits for the display.
    fn set_present_mode(&mut self, _mode: PresentMode) -> AureaResult<()> {
        Ok(())
    }

    /// Moves the target to the format that mixes colours in `space`. True when the target was
    /// remade, so the next frame redraws in full. A backend whose target cannot change ignores it.
    fn set_blend_space(&mut self, _space: BlendSpace) -> AureaResult<bool> {
        Ok(false)
    }

    /// The last frame's pixels, `0xAARRGGBB` rows top to bottom, with its width and height, for a
    /// backend that draws somewhere it can read back.
    fn frame_pixels(&self) -> Option<(&[u32], u32, u32)> {
        None
    }

    /// Whether the backend supports a dual-source-blend text path (coverage composited per RGB
    /// channel).
    fn supports_dual_source(&self) -> bool {
        false
    }

    /// Upload instance arrays from `plan`, record painter-order draws, and present one frame.
    fn present_frame(
        &mut self,
        plan: &FramePlan,
        rects: &[RectInstance],
        shapes: &[ShapeInstance],
    ) -> AureaResult<FrameOutcome>;
}
