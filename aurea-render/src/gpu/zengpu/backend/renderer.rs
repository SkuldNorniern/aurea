//! The ZenGPU renderer type, and how it is made on a window or offscreen.

use super::super::buffer::GrowableBuffer;
use super::super::clips::ClipMasks;
use super::super::surface::create_surface;
use crate::surface::{frame_len, scale_or_one};
use aurea_raster::geometry::size::Size;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use zengpu::hal::{GpuDevice, Surface};
use zengpu::native::NativeOffscreenTarget;

use aurea_foundation::AureaResult;
use zengpu::hal::{FilterMode, SamplerDesc, WindowHandles};

use super::context::ZenGpuContext;
use super::target::{OFFSCREEN_FORMAT, Offscreen, Target};
use super::{ZenGpuBackend, gpu_err};
use crate::gpu::Gpu2dRenderer;
use crate::surface::pixel_size;

/// The GPU renderer on ZenGPU. Use it through the `Renderer` trait.
pub type ZenGpuRenderer = Gpu2dRenderer<ZenGpuBackend>;

impl ZenGpuRenderer {
    /// Creates a renderer for the window `handles` on a new context. `size` is in logical pixels
    /// and the surface is that times `scale_factor`, which counts as at least 1.0, and as 1.0 for
    /// NaN or infinity. Fails past 16384 by 16384 device pixels in all.
    pub fn new(
        handles: &WindowHandles,
        size: impl Into<Size<u32>>,
        scale_factor: f32,
    ) -> AureaResult<Self> {
        Self::with_context(handles, Arc::new(ZenGpuContext::new()?), size, scale_factor)
    }

    /// Creates a renderer for the window `handles` on `context`, so it shares the GPU and its
    /// pipelines with other renderers on it. Sizes as [`new`](Self::new).
    pub fn with_context(
        handles: &WindowHandles,
        context: Arc<ZenGpuContext>,
        size: impl Into<Size<u32>>,
        scale_factor: f32,
    ) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        let scale = scale_or_one(scale_factor);
        let (pw, ph) = pixel_size(width, height, scale, None);
        frame_len((pw, ph))?;

        let surface = create_surface(context.device(), handles, pw, ph).map_err(gpu_err)?;
        Self::on_target(
            Target::Window(Box::new(surface)),
            context,
            width,
            height,
            scale,
        )
    }

    /// A renderer drawing into a texture of its own instead of a window. `size` is in logical
    /// pixels at `scale_factor`; both as in [`new`](Self::new).
    ///
    /// Each present waits for the GPU and reads the frame back. The last frame is then there for
    /// `Renderer::frame_output`.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use aurea_render::{Renderer, ZenGpuContext, ZenGpuRenderer};
    ///
    /// fn render_once() -> aurea_foundation::AureaResult<()> {
    ///     let context = Arc::new(ZenGpuContext::new()?);
    ///     let mut renderer = ZenGpuRenderer::offscreen(context, (640, 480), 2.0)?;
    ///     // Draw into the frame here, then drop it before ending the frame.
    ///     let frame = renderer.begin_frame()?;
    ///     drop(frame);
    ///     renderer.end_frame()?;
    ///     let _pixels = renderer.frame_output();
    ///     Ok(())
    /// }
    /// ```
    pub fn offscreen(
        context: Arc<ZenGpuContext>,
        size: impl Into<Size<u32>>,
        scale_factor: f32,
    ) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        let scale = scale_or_one(scale_factor);
        let (pw, ph) = pixel_size(width, height, scale, None);
        frame_len((pw, ph))?;
        let target = NativeOffscreenTarget::new(context.device(), OFFSCREEN_FORMAT, pw, ph)
            .map_err(gpu_err)?;
        let offscreen = Offscreen::new(target);
        Self::on_target(Target::Offscreen(offscreen), context, width, height, scale)
    }

    fn on_target(
        target: Target,
        context: Arc<ZenGpuContext>,
        width: u32,
        height: u32,
        scale: f32,
    ) -> AureaResult<Self> {
        let format = match &target {
            Target::Window(surface) => surface.format(),
            Target::Offscreen(_) => OFFSCREEN_FORMAT,
        };
        let seen_landings = context.landings.load(Ordering::Acquire);
        let pipelines = context.shared_pipelines(format)?;
        let sampler = context
            .device()
            .create_sampler(SamplerDesc {
                min_filter: FilterMode::Linear,
                mag_filter: FilterMode::Linear,
                mip_filter: FilterMode::Linear,
                lod_max: 32.0,
                ..SamplerDesc::default()
            })
            .map_err(gpu_err)?;

        let backend = ZenGpuBackend {
            clip_masks: ClipMasks::default(),
            target,
            context,
            pipelines,
            sampler,
            rect_buf: GrowableBuffer::new(Default::default()),
            shape_buf: GrowableBuffer::new(Default::default()),
            gradient_buf: GrowableBuffer::new(Default::default()),
            image_buf: GrowableBuffer::new(Default::default()),
            text_buf: GrowableBuffer::new(Default::default()),
            gradient_instances: Vec::new(),
            image_instances: Vec::new(),
            text_instances: Vec::new(),
            slot_textures: HashMap::new(),
            yuv_looks: HashMap::new(),
            tiles: Default::default(),
            cpu_frame: None,
            backdrop_targets: None,
            kept: None,
            kept_size: (0, 0),
            kept_valid: false,
            wait: Default::default(),
            backdrop_slots: Vec::new(),
            backdrop_base: 0,
            draw_runs: AtomicU32::new(0),
            waker: None,
            seen_landings,
        };
        Ok(Gpu2dRenderer::from_backend(backend, width, height, scale))
    }

    /// The target's size in device pixels.
    pub fn size(&self) -> Size<u32> {
        match &self.backend().target {
            Target::Window(surface) => surface.size(),
            Target::Offscreen(offscreen) => offscreen.target.extent(),
        }
        .into()
    }

    /// The shared GPU context.
    pub fn context(&self) -> &Arc<ZenGpuContext> {
        &self.backend().context
    }
}
