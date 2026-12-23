//! The renderer contract: what drives a frame from recording to its target.

pub use crate::drawing::DrawingContext;
pub use crate::frame::{FrameOutcome, FrameOutput};

use crate::capabilities::GpuFeatures;
use crate::gpu::{GpuCacheLimits, GpuCacheStats, GpuFrameTimings};
use crate::scene::display_list::{DisplayItem, DisplayList};
use crate::surface::{Surface, SurfaceInfo};
use crate::types::PresentMode;
use alloc::boxed::Box;
use alloc::sync::Arc;
use aurea_foundation::AureaResult;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::raster::blend::BlendSpace;

/// Draws frames onto a surface. A renderer belongs to the thread that draws with it.
///
/// Call [`init`](Self::init) once. Then each frame: [`begin_frame`](Self::begin_frame), record
/// into the context, drop it, [`end_frame`](Self::end_frame). Call [`configure`](Self::configure)
/// when the size or scale factor changes. [`CpuRasterizer`](crate::CpuRasterizer) implements it.
///
/// ```
/// use aurea_render::{Color, CpuRasterizer, Renderer, Surface, SurfaceInfo};
///
/// fn draw_frame(renderer: &mut dyn Renderer) -> aurea_foundation::AureaResult<()> {
///     renderer.begin_frame()?.clear(Color::rgb(20, 20, 24))?;
///     renderer.end_frame()?;
///     Ok(())
/// }
///
/// let mut renderer = CpuRasterizer::with_size((0, 0));
/// renderer.init(Surface::Cpu, SurfaceInfo::with_size((8, 8), 1.0))?;
/// draw_frame(&mut renderer)?;
/// assert_eq!(renderer.frame_output().map(|frame| frame.width), Some(8));
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
///
/// An app may implement it for its own backend: a method added later comes with a default.
pub trait Renderer {
    /// Attaches a surface and its initial size.
    fn init(&mut self, surface: Surface, info: SurfaceInfo) -> AureaResult<()>;
    /// A new logical size at the current scale factor.
    fn resize(&mut self, width: u32, height: u32) -> AureaResult<()>;
    /// A new logical size and scale factor together: the one call to make whenever either changes.
    fn configure(&mut self, info: SurfaceInfo) -> AureaResult<()>;
    /// Starts a frame and hands back a context to record into. Drop the context before
    /// [`end_frame`](Self::end_frame).
    fn begin_frame(&mut self) -> AureaResult<Box<dyn DrawingContext + '_>>;
    /// Draws the recorded frame and presents it. The outcome tells whether it reached the target;
    /// see [`FrameOutcome::needs_redraw`].
    fn end_frame(&mut self) -> AureaResult<FrameOutcome>;
    /// Releases resources held by the renderer.
    fn cleanup(&mut self);

    /// The area the next `end_frame` redraws, in logical pixels. `None` for the whole canvas.
    /// Optional: a renderer may redraw more.
    fn set_damage(&mut self, _damage: Option<Rect>) {}

    /// The display list of the last frame, for hit testing. `None` when the renderer keeps none.
    fn display_list(&self) -> Option<&DisplayList> {
        None
    }

    /// Drops the recorded items `keep` says no to, before [`end_frame`](Self::end_frame) draws
    /// them. For splitting a frame's cost by part. Does nothing when the renderer keeps no list.
    fn retain_items(&mut self, keep: &mut dyn FnMut(&DisplayItem) -> bool) {
        let _ = keep;
    }

    /// The pixels of the last frame, in physical pixels. `None` when the renderer keeps no frame
    /// to read, or none has been drawn yet.
    fn frame_output(&self) -> Option<FrameOutput<'_>> {
        None
    }

    /// Damage region of the last frame, if known.
    fn last_frame_damage(&self) -> Option<Rect> {
        None
    }

    /// Frees caches and scratch the renderer can rebuild, between frames, for when the system
    /// reports memory low. The frame buffer and state a frame needs stay.
    fn trim_memory(&mut self) {}

    /// Frees the drawn frame too, while nothing shows it, as when its window is minimized: the
    /// next frame allocates again and draws whole. Whatever shows [`Self::frame_output`] lets go
    /// of it first.
    fn release_frame(&mut self) {
        self.trim_memory();
    }

    /// Sets cached GPU image limits between frames. CPU renderers ignore this.
    fn set_gpu_cache_limits(&mut self, _limits: GpuCacheLimits) {}

    /// Caps the threads a CPU frame draws on, as [`CpuRasterizer::set_threads`] does. GPU
    /// renderers ignore this.
    ///
    /// [`CpuRasterizer::set_threads`]: crate::CpuRasterizer::set_threads
    fn set_cpu_threads(&mut self, _threads: Option<usize>) {}

    /// The space a CPU frame mixes colours in, as [`CpuRasterizer::set_blend_space`] does. GPU
    /// renderers draw their CPU frames in it and tell the backend, which may follow its surface.
    ///
    /// [`CpuRasterizer::set_blend_space`]: crate::CpuRasterizer::set_blend_space
    fn set_blend_space(&mut self, _space: BlendSpace) {}

    /// How a GPU window waits for the display, [`PresentMode::Vsync`] by default. Others ignore it.
    fn set_present_mode(&mut self, _mode: PresentMode) -> AureaResult<()> {
        Ok(())
    }

    /// Cached image payload estimates; `None` for a CPU renderer.
    fn gpu_cache_stats(&self) -> Option<GpuCacheStats> {
        None
    }

    /// Turns on wall-clock timing of the GPU stages: resolve, CPU fallback and presentation. Off
    /// by default.
    fn set_gpu_timing_enabled(&mut self, _enabled: bool) {}

    /// Stage times of the last `end_frame`. `None` when timing is off or the renderer is not a
    /// GPU renderer.
    fn gpu_frame_timings(&self) -> Option<GpuFrameTimings> {
        None
    }

    /// What this renderer draws itself; anything else falls back or is left out, as the
    /// renderer's [`crate::Fallback`] says. The CPU rasterizer draws everything.
    fn features(&self) -> GpuFeatures {
        GpuFeatures::ALL
    }

    /// Whether finished background work, like filtered mips, waits for another frame to show.
    /// Check it after `end_frame`: when true, draw once more.
    fn wants_frame(&self) -> bool {
        false
    }

    /// A call the renderer makes, from any thread, whenever background work finishes that
    /// [`wants_frame`](Self::wants_frame) will then report. Renderers without such work ignore it.
    fn set_waker(&mut self, _waker: FrameWaker) {}
}

/// What a renderer calls when it wants a frame; see [`Renderer::set_waker`].
pub type FrameWaker = Arc<dyn Fn() + Send + Sync>;
