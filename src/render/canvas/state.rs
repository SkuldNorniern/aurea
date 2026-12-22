//! What a canvas keeps between frames, and its identity.

use std::cell::RefCell;
use std::mem;
use std::rc::Rc;
#[cfg(feature = "zengpu")]
use std::sync::Arc;

#[cfg(feature = "zengpu")]
use aurea_render::ZenGpuContext;

#[cfg(feature = "zengpu")]
use super::backend::{GpuBuild, GpuWarmup};
use aurea_render::{
    BlendSpace, Color, DisplayItem, GpuCacheLimits, PresentMode, Rect, Renderer, SurfaceInfo,
};
use aurea_runtime::DamageRegion;

use super::DrawCallback;
#[cfg(feature = "zengpu")]
use super::fallback::GpuFallback;

/// A canvas's renderer, shared with its scheduler entry; empty until a GPU canvas is attached.
pub(crate) type RendererSlot = Rc<RefCell<MaybeRenderer>>;
pub(crate) type MaybeRenderer = Option<Box<dyn Renderer>>;

/// Says which recorded items a frame keeps.
pub(crate) type ItemFilter = Box<dyn FnMut(&DisplayItem) -> bool>;

#[cfg(feature = "zengpu")]
pub(crate) type GpuLostHandler = Box<dyn FnMut(&Arc<ZenGpuContext>) -> Option<Arc<ZenGpuContext>>>;

pub(crate) struct CanvasState {
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    /// The device size the platform last reported, if it reports one.
    pub pixels: Option<(u32, u32)>,
    pub damage: DamageRegion,
    pub background_color: Color,
    pub draw_callback: Option<DrawCallback>,
    pub needs_redraw: bool,
    /// Frames in a row that failed; a frame that succeeds resets it.
    pub failed_frames: u32,
    /// Physical-pixel damage rect from the previous rendered frame.
    pub prev_frame_damage: Option<Rect>,
    pub gpu_cache_limits: Option<GpuCacheLimits>,
    pub gpu_timing_enabled: bool,
    /// Set by [`Canvas::set_item_filter`](super::Canvas::set_item_filter).
    pub item_filter: Option<ItemFilter>,
    /// CPU settings, kept for a CPU renderer made later: a GPU canvas's warm-up or fallback.
    pub cpu_threads: Option<usize>,
    pub blend_space: BlendSpace,
    /// Kept for a GPU renderer made later.
    pub present_mode: PresentMode,
    /// The device a ZenGPU canvas draws with, once known: given at creation, or made when its
    /// renderer first is.
    #[cfg(feature = "zengpu")]
    pub gpu_context: Option<Arc<ZenGpuContext>>,
    /// Automatically selected contexts share a device on their UI thread.
    #[cfg(feature = "zengpu")]
    pub gpu_context_default: bool,
    /// Set by [`Canvas::no_gpu_recovery`](super::Canvas::no_gpu_recovery).
    #[cfg(feature = "zengpu")]
    pub gpu_no_recovery: bool,
    /// Set by [`Canvas::on_gpu_lost`](super::Canvas::on_gpu_lost).
    #[cfg(feature = "zengpu")]
    pub gpu_lost: Option<GpuLostHandler>,
    /// Set by [`Canvas::new_preferring_gpu`](super::Canvas::new_preferring_gpu): a GPU renderer
    /// that cannot be made gives way to the CPU rasterizer.
    #[cfg(feature = "zengpu")]
    pub gpu_falls_back: bool,
    /// A ZenGPU canvas drawing on the CPU: while its device opens, or for good after it fell back.
    #[cfg(feature = "zengpu")]
    pub on_cpu: bool,
    /// Why the canvas fell back to the CPU, cleared when the GPU takes over.
    #[cfg(feature = "zengpu")]
    pub gpu_fallback: Option<GpuFallback>,
    /// The device a [`Canvas::new_preferring_gpu`](super::Canvas::new_preferring_gpu) canvas
    /// waits for, drawing on the CPU until it opens.
    #[cfg(feature = "zengpu")]
    pub gpu_warmup: Option<Arc<GpuWarmup>>,
    /// The window renderer being made off the UI thread while the CPU draws.
    #[cfg(feature = "zengpu")]
    pub gpu_build: Option<GpuBuild>,
}

impl CanvasState {
    pub fn new(width: u32, height: u32, scale_factor: f32) -> Self {
        Self {
            width,
            height,
            scale_factor,
            pixels: None,
            damage: DamageRegion::default(),
            background_color: Color::rgb(255, 255, 255),
            draw_callback: None,
            needs_redraw: false,
            failed_frames: 0,
            prev_frame_damage: None,
            gpu_cache_limits: None,
            gpu_timing_enabled: false,
            item_filter: None,
            cpu_threads: None,
            blend_space: BlendSpace::default(),
            present_mode: PresentMode::default(),
            #[cfg(feature = "zengpu")]
            gpu_context: None,
            #[cfg(feature = "zengpu")]
            gpu_context_default: false,
            #[cfg(feature = "zengpu")]
            gpu_no_recovery: false,
            #[cfg(feature = "zengpu")]
            gpu_lost: None,
            #[cfg(feature = "zengpu")]
            gpu_falls_back: false,
            #[cfg(feature = "zengpu")]
            on_cpu: false,
            #[cfg(feature = "zengpu")]
            gpu_fallback: None,
            #[cfg(feature = "zengpu")]
            gpu_warmup: None,
            #[cfg(feature = "zengpu")]
            gpu_build: None,
        }
    }

    /// Notes and logs why the canvas draws on the CPU. A device that did not open after it was
    /// lost is `Lost`: the loss is the reason.
    #[cfg(feature = "zengpu")]
    pub fn fall_back(&mut self, reason: GpuFallback) {
        let reason = match (&self.gpu_fallback, reason) {
            (Some(GpuFallback::Lost), GpuFallback::NoDevice(_)) => GpuFallback::Lost,
            (_, reason) => reason,
        };
        log::info!("gpu canvas, drawing on the cpu: {reason:?}");
        self.gpu_fallback = Some(reason);
    }

    /// Repaints everything on the next frame.
    pub fn redraw_all(&mut self) {
        self.damage.add_all();
        self.needs_redraw = true;
    }

    /// Whether a redraw was asked for, clearing the ask.
    pub fn take_redraw(&mut self) -> bool {
        mem::take(&mut self.needs_redraw)
    }
}

/// A canvas's identity, for as long as the process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CanvasId(pub(super) u64);

impl CanvasId {
    /// The raw value, for logging or as a key of the caller's own.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A surface `width` by `height` logical pixels at `scale_factor`, with its device size when known.
pub(super) fn surface_info(
    width: u32,
    height: u32,
    scale_factor: f32,
    pixels: Option<(u32, u32)>,
) -> SurfaceInfo {
    let info = SurfaceInfo::with_size((width, height), scale_factor);
    match pixels {
        Some(size) => info.pixels(size),
        None => info,
    }
}
