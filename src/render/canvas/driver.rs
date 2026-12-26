//! Drawing a canvas's frame and showing it, for its scheduler entry and its own calls alike.

use super::backend::ensure_canvas_renderer;
use super::lifecycle::{
    canvas_id_is_live, request_canvas_redraw_at, take_frame_request, take_full_redraw_request,
};
use super::state::{CanvasId, CanvasState, MaybeRenderer, RendererSlot, surface_info};
use crate::ffi::*;
use crate::platform::presentation::cpu::publish_cpu_buffer;
use crate::render::SurfaceInfo;
use crate::render::canvas::Canvas;
use crate::{AureaError, AureaResult};
use aurea_render::{DrawingContext, FrameOutcome, Rect, RendererBackend};
use aurea_runtime::FrameScheduler;
use std::cell::{Cell, RefCell};
use std::mem;
use std::os::raw::c_void;
use std::ptr::null;
use std::rc::Rc;
#[cfg(feature = "zengpu")]
use std::sync::Arc;
use std::time::{Duration, Instant};

thread_local! {
    static AGAIN: Cell<bool> = const { Cell::new(false) };
}

/// Has the draw callback draw this frame once more before it is shown, for a widget that finds out
/// where things go only while it draws them.
#[cfg(feature = "ui-core")]
pub(crate) fn draw_again() {
    AGAIN.set(true);
}

type Draw<'a> = &'a mut dyn FnMut(&mut dyn DrawingContext) -> AureaResult<()>;

/// What a frame needs of a canvas, borrowed from the canvas or its scheduler entry.
pub(super) struct Driver<'a> {
    pub id: CanvasId,
    pub handle: *mut c_void,
    pub state: &'a RefCell<CanvasState>,
    pub renderer: &'a RendererSlot,
    pub backend: RendererBackend,
}

impl Driver<'_> {
    /// Asks for another full frame after a failure, later each time it keeps failing, unless the
    /// canvas is gone.
    fn retry(&self, error: &AureaError) {
        if !canvas_id_is_live(self.id) {
            return;
        }
        let failures = {
            let mut st = self.state.borrow_mut();
            st.failed_frames = st.failed_frames.saturating_add(1);
            st.redraw_all();
            st.failed_frames
        };
        if failures == 1 {
            log::warn!("Canvas {} frame failed: {error:?}", self.id.get());
        }
        let delay = retry_delay(failures);
        if delay.is_zero() {
            FrameScheduler::schedule_canvas(self.handle);
        } else {
            request_canvas_redraw_at(self.id, Instant::now() + delay);
        }
    }

    fn retrying<T>(&self, result: AureaResult<T>) -> AureaResult<T> {
        result.inspect_err(|error| self.retry(error))
    }

    /// Whether the canvas has a renderer, making a GPU one once its view is attached.
    pub fn ensure_renderer(&self) -> AureaResult<bool> {
        ensure_canvas_renderer(
            self.id,
            self.handle,
            self.state,
            self.renderer,
            self.backend,
        )
    }

    /// Follows the platform's size and scale; false while the view has no area.
    pub fn sync_surface(&self) -> AureaResult<bool> {
        let (mut width, mut height) = (0u32, 0u32);
        let (mut pixel_width, mut pixel_height) = (0u32, 0u32);
        unsafe {
            ng_platform_canvas_get_size(self.handle, &mut width, &mut height);
            ng_platform_canvas_get_pixel_size(self.handle, &mut pixel_width, &mut pixel_height);
        }
        if width == 0 || height == 0 {
            return Ok(false);
        }
        let window = unsafe { ng_platform_canvas_get_window(self.handle) };
        let scale_factor = if window.is_null() {
            self.state.borrow().scale_factor
        } else {
            unsafe { ng_platform_get_scale_factor(window) }
        };
        let info = surface_info(
            width,
            height,
            scale_factor,
            (pixel_width > 0 && pixel_height > 0).then_some((pixel_width, pixel_height)),
        );
        if self.retrying(configure_surface(self.state, self.renderer, info))? {
            // SAFETY: a null buffer tells the canvas to drop its pointer into the old frame
            // buffer, which configuring may have freed.
            unsafe { ng_platform_canvas_update_buffer(self.handle, null(), 0, 0, 0) };
        }
        Ok(true)
    }

    /// Draws a frame over `damage` with `draw`, shows it, and follows what the renderer said.
    pub fn paint(
        &self,
        damage: Option<Rect>,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<()> {
        let mut draw = Some(draw);
        self.paint_with(damage, false, &mut |ctx| match draw.take() {
            Some(draw) => draw(ctx),
            None => Ok(()),
        })
    }

    /// [`Self::paint`] with a `draw` that can run a second time when `can_repeat`.
    fn paint_with(
        &self,
        damage: Option<Rect>,
        can_repeat: bool,
        draw: Draw<'_>,
    ) -> AureaResult<()> {
        // a draw from inside a draw finds the renderer taken, and fails rather than drawing again
        let mut slot = self
            .renderer
            .try_borrow_mut()
            .map_err(|_| AureaError::RenderingFailed)?;
        let result = self.paint_frame(&mut slot, damage, can_repeat, draw);
        drop(slot);
        let (outcome, drawn) = self.retrying(result)?;
        self.state.borrow_mut().failed_frames = 0;
        match outcome {
            FrameOutcome::Presented => self.publish(drawn),
            outcome => self.follow(outcome),
        }
        // background work finished meanwhile: one more frame shows it
        let wants = self
            .renderer
            .try_borrow()
            .is_ok_and(|r| r.as_ref().is_some_and(|r| r.wants_frame()));
        if wants {
            self.state.borrow_mut().redraw_all();
            FrameScheduler::schedule_canvas(self.handle);
        }
        // the first frame is up: the GPU device may start opening
        #[cfg(feature = "zengpu")]
        if let Some(warmup) = self.state.borrow().gpu_warmup.clone() {
            warmup.start();
        }
        Ok(())
    }

    fn paint_frame(
        &self,
        slot: &mut MaybeRenderer,
        damage: Option<Rect>,
        can_repeat: bool,
        draw: Draw<'_>,
    ) -> AureaResult<(FrameOutcome, Option<Rect>)> {
        let background = self.state.borrow().background_color;
        let Some(renderer) = slot.as_mut() else {
            return Ok((FrameOutcome::Retry, None));
        };
        let mut record = |damage| {
            renderer.set_damage(damage);
            let mut ctx = renderer.begin_frame()?;
            ctx.clear(background)?;
            draw(ctx.as_mut())
        };
        AGAIN.set(false);
        record(damage)?;
        if AGAIN.take() && can_repeat && canvas_id_is_live(self.id) {
            record(None)?;
        }
        // the draw may have dropped the canvas
        if !canvas_id_is_live(self.id) {
            *slot = None;
            return Err(AureaError::ElementOperationFailed);
        }
        // taken out while it runs, so it may call back into the canvas
        let filter = self.state.borrow_mut().item_filter.take();
        if let Some(mut keep) = filter {
            renderer.retain_items(&mut keep);
            self.state.borrow_mut().item_filter.get_or_insert(keep);
        }
        let outcome = renderer.end_frame()?;
        Ok((outcome, renderer.last_frame_damage()))
    }

    /// Draws a retained frame: the draw callback over the damage, or the last frame again when
    /// there is no callback.
    pub fn render(&self) -> AureaResult<()> {
        let (damage, callback) = {
            let mut st = self.state.borrow_mut();
            (st.damage.take(), st.draw_callback.clone())
        };
        let Some(callback) = callback else {
            let drawn = self
                .renderer
                .try_borrow()
                .is_ok_and(|r| r.as_ref().is_some_and(|r| r.frame_output().is_some()));
            if drawn {
                self.publish(None);
                return Ok(());
            }
            return self.paint(damage, |_| Ok(()));
        };
        self.paint_with(damage, true, &mut |ctx| match callback.try_borrow_mut() {
            Ok(mut callback) => callback(ctx),
            Err(_) => Ok(()),
        })
    }

    /// Hands a CPU frame to the platform, refreshing what this frame and the one before drew;
    /// `None` refreshes all of it.
    fn publish(&self, drawn: Option<Rect>) {
        #[cfg(feature = "zengpu")]
        if self.backend == RendererBackend::ZenGpu && !self.state.borrow().on_cpu {
            return;
        }
        let slot = self.renderer.borrow();
        let Some(frame) = slot.as_ref().and_then(|r| r.frame_output()) else {
            return;
        };
        let refresh = {
            let mut st = self.state.borrow_mut();
            let before = mem::replace(&mut st.prev_frame_damage, drawn);
            drawn.zip(before).map(|(a, b)| a.union(b))
        };
        unsafe {
            publish_cpu_buffer(
                self.handle,
                frame.bytes().as_ptr(),
                frame.size(),
                frame.width,
                frame.height,
                refresh,
            );
        }
    }

    /// Acts on a frame the renderer did not show.
    fn follow(&self, outcome: FrameOutcome) {
        match outcome {
            FrameOutcome::Presented | FrameOutcome::Unchanged => {}
            FrameOutcome::Suspended => self.state.borrow_mut().needs_redraw = true,
            FrameOutcome::Retry => {
                self.state.borrow_mut().needs_redraw = true;
                FrameScheduler::schedule_canvas(self.handle);
            }
            FrameOutcome::Recreate => {
                *self.renderer.borrow_mut() = None;
                #[cfg(feature = "zengpu")]
                replace_lost_context(self.state);
                self.state.borrow_mut().redraw_all();
                FrameScheduler::schedule_canvas(self.handle);
            }
            _ => {}
        }
    }

    /// The scheduler's turn for this canvas: takes the frame asks, then draws when one is due.
    fn serve(&self, id: CanvasId) -> AureaResult<()> {
        if !canvas_id_is_live(self.id) {
            return Ok(());
        }
        let frame = take_frame_request(id);
        if take_full_redraw_request(id) {
            self.state.borrow_mut().redraw_all();
        } else if frame {
            self.state.borrow_mut().needs_redraw = true;
        }
        if !self.retrying(self.ensure_renderer())? || !self.sync_surface()? {
            self.state.borrow_mut().needs_redraw = true;
            return Ok(());
        }
        if !self.state.borrow_mut().take_redraw() {
            return Ok(());
        }
        self.render()
    }
}

/// How long the retry after the `failures`th failed frame in a row waits: none for the first,
/// then doubling up to a cap.
fn retry_delay(failures: u32) -> Duration {
    const FIRST: Duration = Duration::from_millis(16);
    const CAP: Duration = Duration::from_secs(1);
    match failures {
        0 | 1 => Duration::ZERO,
        n => FIRST
            .saturating_mul(1u32.checked_shl(n - 2).unwrap_or(u32::MAX))
            .min(CAP),
    }
}

#[cfg(feature = "zengpu")]
pub(super) fn replace_lost_context(state: &RefCell<CanvasState>) {
    let (lost, mut handler, default_context, no_recovery) = {
        let mut st = state.borrow_mut();
        let Some(lost) = st.gpu_context.clone().filter(|c| c.is_lost()) else {
            return;
        };
        (
            lost,
            st.gpu_lost.take(),
            st.gpu_context_default,
            st.gpu_no_recovery,
        )
    };
    let chosen = handler.as_mut().and_then(|handler| handler(&lost));
    let handler_chose = chosen.is_some();
    // the handler may have installed a context itself
    let replaced = state
        .borrow()
        .gpu_context
        .as_ref()
        .is_some_and(|current| !Arc::ptr_eq(current, &lost));
    let fresh = if replaced {
        None
    } else {
        chosen.or_else(|| {
            if no_recovery {
                None
            } else if default_context {
                super::backend::replace_default(&lost).ok()
            } else {
                lost.replacement().ok()
            }
        })
    };
    let mut st = state.borrow_mut();
    if st.gpu_lost.is_none() {
        st.gpu_lost = handler;
    }
    if !replaced {
        // a canvas that falls back opens a default device itself if this leaves it none; the
        // reason stays only if that fails too
        if fresh.is_none() && st.gpu_falls_back {
            st.gpu_fallback = Some(super::fallback::GpuFallback::Lost);
        }
        st.gpu_context = fresh;
        st.gpu_context_default = default_context && !handler_chose;
    }
}

/// Configures the renderer for `info` when it differs from the last; the state keeps the old
/// extent until that succeeds.
fn configure_surface(
    state: &RefCell<CanvasState>,
    renderer: &RendererSlot,
    info: SurfaceInfo,
) -> AureaResult<bool> {
    let changed = {
        let st = state.borrow();
        info.width != st.width
            || info.height != st.height
            || info.pixels != st.pixels.map(Into::into)
            || (info.scale_factor - st.scale_factor).abs() > f32::EPSILON
    };
    if !changed {
        return Ok(false);
    }
    if let Some(r) = renderer
        .try_borrow_mut()
        .map_err(|_| AureaError::RenderingFailed)?
        .as_mut()
    {
        r.configure(info.clone())?;
    }
    let mut st = state.borrow_mut();
    st.width = info.width;
    st.height = info.height;
    st.scale_factor = info.scale_factor;
    st.pixels = info.pixels.map(Into::into);
    st.redraw_all();
    Ok(true)
}

impl Canvas {
    pub(super) fn driver(&self) -> Driver<'_> {
        Driver {
            id: self.id(),
            handle: self.handle,
            state: &self.state,
            renderer: &self.renderer,
            backend: self.backend,
        }
    }

    pub(super) fn register_with_scheduler(&self) {
        let handle = self.handle as usize;
        let id = self.id();
        let state = Rc::clone(&self.state);
        let renderer = Rc::clone(&self.renderer);
        let backend = self.backend;
        let callback: Rc<dyn Fn() -> AureaResult<()>> = Rc::new(move || {
            Driver {
                id,
                handle: handle as *mut c_void,
                state: &state,
                renderer: &renderer,
                backend,
            }
            .serve(id)
        });
        FrameScheduler::register_canvas(self.handle, callback);
    }

    /// The driver with its renderer and surface up to date, for a draw outside the scheduler.
    pub(super) fn ready(&self) -> AureaResult<Driver<'_>> {
        self.ensure_live()?;
        let driver = self.driver();
        if !driver.ensure_renderer()? {
            return Err(AureaError::ElementOperationFailed);
        }
        driver.sync_surface()?;
        Ok(driver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurea_render::{CpuRasterizer, FrameOutput, Renderer, Surface};
    use std::cell::Cell;

    struct FailOnce {
        raster: CpuRasterizer,
        attempts: Rc<Cell<u32>>,
    }

    impl Renderer for FailOnce {
        fn init(&mut self, surface: Surface, info: SurfaceInfo) -> AureaResult<()> {
            self.raster.init(surface, info)
        }
        fn resize(&mut self, width: u32, height: u32) -> AureaResult<()> {
            self.raster.resize(width, height)
        }
        fn configure(&mut self, info: SurfaceInfo) -> AureaResult<()> {
            self.attempts.set(self.attempts.get() + 1);
            if self.attempts.get() == 1 {
                return Err(AureaError::RenderingFailed);
            }
            self.raster.configure(info)
        }
        fn begin_frame(&mut self) -> AureaResult<Box<dyn DrawingContext + '_>> {
            self.raster.begin_frame()
        }
        fn end_frame(&mut self) -> AureaResult<FrameOutcome> {
            self.raster.end_frame()
        }
        fn cleanup(&mut self) {
            self.raster.cleanup();
        }
        fn frame_output(&self) -> Option<FrameOutput<'_>> {
            self.raster.frame_output()
        }
    }

    #[test]
    fn a_failed_configuration_is_retried_before_committing_the_extent() {
        let state = RefCell::new(CanvasState::new(16, 16, 1.0));
        let attempts = Rc::new(Cell::new(0));
        let renderer: RendererSlot = Rc::new(RefCell::new(Some(Box::new(FailOnce {
            raster: CpuRasterizer::with_size((16, 16)),
            attempts: Rc::clone(&attempts),
        }))));
        let info = SurfaceInfo::with_size((32, 24), 2.0);
        let extent = |state: &RefCell<CanvasState>| {
            let st = state.borrow();
            (st.width, st.height, st.scale_factor)
        };
        assert!(configure_surface(&state, &renderer, info.clone()).is_err());
        assert_eq!(extent(&state), (16, 16, 1.0));
        assert!(configure_surface(&state, &renderer, info.clone()).expect("retry"));
        assert!(!configure_surface(&state, &renderer, info).expect("unchanged extent"));
        assert_eq!(attempts.get(), 2);
        assert_eq!(extent(&state), (32, 24, 2.0));
        assert!(state.borrow().needs_redraw);
    }
}
