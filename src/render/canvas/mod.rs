use crate::Window;
use crate::elements::{Element, NativeElement};
use crate::ffi::*;
#[cfg(feature = "wgpu")]
use crate::integration::wgpu::Target;
#[cfg(feature = "wgpu")]
use crate::platform::handles::{NativeWindowHandle, native_handle_from_canvas_ptr};
use crate::registry::handle_key;
use crate::window::require_ui;
use crate::{AureaError, AureaResult};
use aurea_render::{
    BlendSpace, ClickCallback, Color, CpuRasterizer, DisplayItem, DrawingContext, GpuCacheLimits,
    GpuCacheStats, GpuFeatures, GpuFrameTimings, HoverCallback, InteractionRegistry, InteractiveId,
    Point, PresentMode, Renderer, RendererBackend, Size, Surface,
};
use aurea_runtime::FrameScheduler;
use aurea_runtime::{FrameInfo, TickerId};
use std::cell::{RefCell, RefMut};
use std::os::raw::c_void;
use std::ptr::null_mut;
use std::rc::Rc;
#[cfg(feature = "zengpu")]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "zengpu")]
use aurea_render::ZenGpuContext;
#[cfg(feature = "wgpu")]
use wgpu::{Instance, Surface as WgpuSurface, SurfaceTarget};

mod backend;
mod driver;
#[cfg(feature = "zengpu")]
mod fallback;
mod lifecycle;
mod painter;
mod state;
mod weak;

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) use lifecycle::register_host_canvas;
pub(crate) use lifecycle::{
    notify_canvas_destroyed, redraw_canvases_in, release_frames_in, trim_renderers,
};

#[cfg(feature = "zengpu")]
pub use fallback::GpuFallback;
use lifecycle::{CanvasCleanup, frame_ticker, next_canvas_id, register_canvas_state};
pub use lifecycle::{request_canvas_redraw, request_canvas_redraw_at};
pub use painter::Painter;
pub use state::CanvasId;
use state::{CanvasState, MaybeRenderer, RendererSlot, surface_info};
pub use weak::WeakCanvas;

/// The longest side a canvas is made with, in logical pixels.
const MAX_SIDE: u32 = 16_384;

/// The largest side, in logical pixels, of a canvas that [`Canvas::new_preferring_gpu`] draws on
/// the CPU, since the device costs more there than it saves: up to 512 the CPU frame was faster
/// than the GPU one and the swap chain triples the memory (`cargo bench --bench gpu --features
/// zengpu`, its small-canvas section). 256 leaves room for frames that redraw all of it.
#[cfg(feature = "zengpu")]
const SMALL_CANVAS: u32 = 256;

/// Whether both sides are within [`SMALL_CANVAS`].
#[cfg(feature = "zengpu")]
fn is_small(width: u32, height: u32) -> bool {
    width <= SMALL_CANVAS && height <= SMALL_CANVAS
}

/// What a canvas draws, held by the UI thread that runs it.
pub(crate) type DrawCallback = Rc<RefCell<dyn FnMut(&mut dyn DrawingContext) -> AureaResult<()>>>;

/// A native view that an app draws on, with a [`DrawingContext`]. Clones are the same canvas.
///
/// ```rust,no_run
/// use aurea::render::{Canvas, Color, Paint, PaintStyle, Rect, RendererBackend};
/// use aurea::{AureaResult, Window};
///
/// fn main() -> AureaResult<()> {
///     let mut window = Window::new("Canvas", (400, 300))?;
///     let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
///     canvas.set_background_color(Color::rgb(20, 20, 35));
///     canvas.set_draw_callback(|ctx| {
///         let paint = Paint::new().color(Color::rgb(100, 150, 200)).style(PaintStyle::Fill);
///         ctx.draw_rect(Rect::new(50.0, 50.0, 200.0, 150.0), &paint)
///     })?;
///     window.set_content(canvas)?;
///     window.run()?;
///     Ok(())
/// }
/// ```
#[derive(Clone)]
pub struct Canvas {
    pub(crate) handle: *mut c_void,
    pub(crate) state: Rc<RefCell<CanvasState>>,
    pub(crate) renderer: RendererSlot,
    pub(crate) backend: RendererBackend,
    interaction_registry: Rc<InteractionRegistry>,
    #[cfg(feature = "wgpu")]
    surface_handle: Rc<Option<NativeWindowHandle>>,
    _cleanup: Rc<CanvasCleanup>,
}

struct CanvasBuildGuard {
    handle: *mut c_void,
    armed: bool,
}

impl CanvasBuildGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CanvasBuildGuard {
    fn drop(&mut self) {
        if self.armed {
            unsafe { ng_platform_destroy_element(self.handle) };
        }
    }
}

impl Canvas {
    pub(crate) fn ensure_live(&self) -> AureaResult<()> {
        if self._cleanup.live.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(AureaError::ElementOperationFailed)
        }
    }
    /// The canvas's native view, or null once the canvas is gone.
    pub fn native_handle(&self) -> *mut c_void {
        if self.ensure_live().is_err() {
            return null_mut();
        }
        unsafe { ng_platform_canvas_get_native_handle(self.handle) }
    }

    /// The parent window's handle, or null once the canvas is gone.
    pub fn window_handle(&self) -> *mut c_void {
        if self.ensure_live().is_err() {
            return null_mut();
        }
        unsafe { ng_platform_canvas_get_window(self.handle) }
    }

    /// The features the canvas's renderer draws itself, such as [`GpuFeatures::path_clips`]. A
    /// frame needing more goes to the CPU unless the renderer's fallback leaves it out. All of
    /// them before the renderer exists, or while it is borrowed.
    pub fn features(&self) -> GpuFeatures {
        self.renderer
            .try_borrow()
            .ok()
            .and_then(|r| r.as_ref().map(|r| r.features()))
            .unwrap_or(GpuFeatures::ALL)
    }

    /// Caps the threads a CPU canvas draws a frame on; `None` uses the machine's cores, up to 8,
    /// and 1 draws on the UI thread only. A GPU canvas keeps it for when it draws on the CPU.
    pub fn set_cpu_threads(&self, threads: Option<usize>) -> AureaResult<()> {
        let (mut state, mut slot) = self.settings()?;
        state.cpu_threads = threads;
        if let Some(renderer) = slot.as_mut() {
            renderer.set_cpu_threads(threads);
        }
        Ok(())
    }

    /// The space this canvas mixes colours in, [`BlendSpace::Linear`] by default; the CPU and
    /// ZenGPU renderers agree. ZenGPU remakes its swap chain when the space changes, and draws
    /// the next frame in full. A platform that offers no plain (non-sRGB) surface keeps linear.
    pub fn set_blend_space(&self, space: BlendSpace) -> AureaResult<()> {
        let (mut state, mut slot) = self.settings()?;
        state.blend_space = space;
        if let Some(renderer) = slot.as_mut() {
            renderer.set_blend_space(space);
        }
        Ok(())
    }

    /// The state and renderer between frames, to change a setting both keep.
    fn settings(&self) -> AureaResult<(RefMut<'_, CanvasState>, RefMut<'_, MaybeRenderer>)> {
        self.ensure_live()?;
        let state = self
            .state
            .try_borrow_mut()
            .map_err(|_| AureaError::RenderingFailed)?;
        let slot = self
            .renderer
            .try_borrow_mut()
            .map_err(|_| AureaError::RenderingFailed)?;
        Ok((state, slot))
    }

    /// Sets cached GPU image limits between frames, including before the renderer
    /// is created. Limits survive GPU recreation. CPU canvases ignore them.
    pub fn set_gpu_cache_limits(&self, limits: GpuCacheLimits) -> AureaResult<()> {
        let (mut state, mut slot) = self.settings()?;
        state.gpu_cache_limits = Some(limits);
        if let Some(renderer) = slot.as_mut() {
            renderer.set_gpu_cache_limits(limits);
        }
        Ok(())
    }

    /// How a GPU canvas's window waits for the display: [`PresentMode::Vsync`] by default, the least
    /// video memory. Kept for a GPU renderer made later; a CPU canvas ignores it.
    pub fn set_present_mode(&self, mode: PresentMode) -> AureaResult<()> {
        let (mut state, mut slot) = self.settings()?;
        state.present_mode = mode;
        match slot.as_mut() {
            Some(renderer) => renderer.set_present_mode(mode),
            None => Ok(()),
        }
    }

    /// Estimated cached GPU image payload. `None` before GPU creation, for a CPU
    /// canvas, or while its renderer is borrowed by a draw callback.
    pub fn gpu_cache_stats(&self) -> Option<GpuCacheStats> {
        self.ensure_live().ok()?;
        self.renderer.try_borrow().ok()?.as_ref()?.gpu_cache_stats()
    }

    /// Enables GPU renderer host-stage timers between frames. The setting survives
    /// renderer recreation. Disabled by default; CPU canvases ignore it.
    pub fn set_gpu_timing_enabled(&self, enabled: bool) -> AureaResult<()> {
        let (mut state, mut slot) = self.settings()?;
        state.gpu_timing_enabled = enabled;
        if let Some(renderer) = slot.as_mut() {
            renderer.set_gpu_timing_enabled(enabled);
        }
        Ok(())
    }

    /// Sets a filter every frame passes after its draw callback and before it is drawn: items it
    /// says no to are dropped. For splitting a frame's cost by part, such as the tiles from the
    /// chrome. The filter must not draw on this canvas. [`Self::clear_item_filter`] removes it.
    pub fn set_item_filter(
        &self,
        keep: impl FnMut(&DisplayItem) -> bool + 'static,
    ) -> AureaResult<()> {
        self.settings()?.0.item_filter = Some(Box::new(keep));
        Ok(())
    }

    /// Removes the filter [`Self::set_item_filter`] set.
    pub fn clear_item_filter(&self) -> AureaResult<()> {
        self.settings()?.0.item_filter = None;
        Ok(())
    }

    /// Last GPU renderer stage times. `None` while disabled, before its first frame,
    /// for a CPU canvas, or while the draw callback borrows the renderer.
    pub fn gpu_frame_timings(&self) -> Option<GpuFrameTimings> {
        self.ensure_live().ok()?;
        self.renderer
            .try_borrow()
            .ok()?
            .as_ref()?
            .gpu_frame_timings()
    }

    /// The renderer drawing this canvas now. A [`Self::new_preferring_gpu`] canvas says `Cpu`
    /// while its device opens, from before the first frame on, and `ZenGpu` once the GPU draws; it
    /// stays `Cpu` when no device opens or its surface cannot be made.
    ///
    /// ```rust,no_run
    /// use aurea::render::Canvas;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let canvas = Canvas::new_preferring_gpu((800, 600))?;
    /// // `Cpu` until the device is open: the first frames draw there
    /// println!("drawing with {:?}", canvas.backend());
    /// # Ok(())
    /// # }
    /// ```
    pub fn backend(&self) -> RendererBackend {
        #[cfg(feature = "zengpu")]
        {
            let st = self.state.borrow();
            if st.on_cpu || st.gpu_warmup.is_some() {
                return RendererBackend::Cpu;
            }
        }
        self.backend
    }

    /// Why a canvas that wanted the GPU draws on the CPU now. `None` while the GPU draws, while
    /// the device is still opening, and for a canvas made with [`RendererBackend::Cpu`] or sized
    /// under the small-canvas rule, which chose the CPU.
    ///
    /// ```rust,no_run
    /// use aurea::render::Canvas;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let canvas = Canvas::new_preferring_gpu((800, 600))?;
    /// if let Some(why) = canvas.gpu_fallback() {
    ///     println!("no GPU: {why:?}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "zengpu")]
    pub fn gpu_fallback(&self) -> Option<GpuFallback> {
        let st = self.state.borrow();
        if self.backend == RendererBackend::Cpu || st.on_cpu {
            st.gpu_fallback.clone()
        } else {
            None
        }
    }

    /// Width and height of the canvas.
    pub fn size(&self) -> Size<u32> {
        let st = self.state.borrow();
        Size::new(st.width, st.height)
    }

    /// Create a wgpu surface from this canvas.
    ///
    /// # Errors
    ///
    /// `Unsupported` when the platform gives no handle wgpu takes: under X11, when aurea was built
    /// without the X11-XCB development files. `ElementOperationFailed` when wgpu refuses it.
    ///
    /// ```rust,no_run
    /// use aurea::render::{Canvas, RendererBackend};
    /// use wgpu::Instance;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let canvas = Canvas::new((800, 600), RendererBackend::Cpu)?;
    /// let instance = Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    /// let surface = canvas.create_wgpu_surface(&instance)?;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "wgpu")]
    pub fn create_wgpu_surface<'canvas>(
        &'canvas self,
        instance: &Instance,
    ) -> AureaResult<WgpuSurface<'canvas>> {
        self.ensure_live()?;
        let target = self.surface_handle.as_ref().as_ref().ok_or(AureaError::unsupported(
            "a wgpu surface on this canvas: no handle (under X11, build with the X11-XCB development files)",
        ))?;
        instance
            .create_surface(SurfaceTarget::from(Target(target)))
            .map_err(|_| AureaError::ElementOperationFailed)
    }

    /// A canvas on the GPU, or the CPU when no GPU device opens or its surface cannot be made.
    /// Without the `zengpu` feature it is always the CPU.
    ///
    /// The device opens on a worker thread. The first frames draw on the CPU meanwhile, and the
    /// GPU takes over once it is open, so the window shows as fast as a CPU canvas does.
    /// [`Self::gpu_fallback`] gives the reason when it stays on the CPU.
    ///
    /// The `AUREA_RENDERER` environment variable, read once per process, overrides the choice:
    /// `cpu` makes every such canvas a CPU one and opens no device, and `gpu` lifts the
    /// small-canvas rule. Anything else, or nothing, leaves the choice as above. It never
    /// changes [`Self::new`].
    ///
    /// A canvas small enough on both sides, in logical pixels, is a CPU canvas, since a device
    /// costs more there than it saves. That is a choice, not a fallback.
    pub fn new_preferring_gpu(size: impl Into<Size<u32>>) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        #[cfg(feature = "zengpu")]
        {
            let choice = fallback::renderer_choice();
            if choice == fallback::RendererChoice::Cpu {
                let canvas = Self::new((width, height), RendererBackend::Cpu)?;
                canvas.state.borrow_mut().gpu_fallback = Some(GpuFallback::Disabled);
                return Ok(canvas);
            }
            if choice != fallback::RendererChoice::Gpu && is_small(width, height) {
                return Self::new((width, height), RendererBackend::Cpu);
            }
            let canvas = Self::new((width, height), RendererBackend::ZenGpu)?;
            let mut st = canvas.state.borrow_mut();
            st.gpu_falls_back = true;
            match backend::gpu_warmup() {
                Some(warmup) => st.gpu_warmup = Some(warmup),
                // the default device is open and in use already; if it is gone the first frame
                // opens one, or falls back
                None => {
                    if let Ok(context) = backend::default_gpu_context(None) {
                        st.gpu_context = Some(context);
                        st.gpu_context_default = true;
                    }
                }
            }
            drop(st);
            Ok(canvas)
        }
        #[cfg(not(feature = "zengpu"))]
        Self::new((width, height), RendererBackend::Cpu)
    }

    /// A canvas of `size` logical pixels drawn by `backend`. `RendererBackend::ZenGpu` needs the
    /// `zengpu` feature.
    ///
    /// Fails when a side is past 16384, or the native view or the renderer cannot be made. A side
    /// of 0 is allowed; layout may give it a size later.
    pub fn new(size: impl Into<Size<u32>>, backend: RendererBackend) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(AureaError::RenderingFailed);
        }
        require_ui()?;
        let handle = unsafe { ng_platform_create_canvas(width as i32, height as i32) };
        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        let mut guard = CanvasBuildGuard {
            handle,
            armed: true,
        };
        let id = next_canvas_id();

        let renderer = match backend {
            RendererBackend::Cpu => {
                let mut renderer: Box<dyn Renderer> =
                    Box::new(CpuRasterizer::with_size((width, height)));
                renderer.init(Surface::Cpu, surface_info(width, height, 1.0, None))?;
                Some(renderer)
            }
            #[cfg(feature = "zengpu")]
            RendererBackend::ZenGpu => {
                unsafe { ng_platform_canvas_set_gpu_owned(handle, 1) };
                None
            }
            _ => return Err(AureaError::RenderingFailed),
        };

        let scale_factor = unsafe {
            let window = ng_platform_canvas_get_window(handle);
            if !window.is_null() {
                ng_platform_get_scale_factor(window)
            } else {
                1.0
            }
        };

        let state = Rc::new(RefCell::new(CanvasState::new(width, height, scale_factor)));
        let renderer: RendererSlot = Rc::new(RefCell::new(renderer));
        let interaction_registry = Rc::new(InteractionRegistry::new());

        #[cfg(feature = "wgpu")]
        // a canvas without one still draws; only a wgpu surface on it fails
        let surface_handle = Rc::new(native_handle_from_canvas_ptr(unsafe {
            ng_platform_canvas_get_native_handle(handle)
        }));

        let drawn = Rc::downgrade(&state);
        let native = NativeElement::canvas(handle).redraws(move |view, rect| {
            let Some(r) = rect else {
                unsafe { ng_platform_canvas_invalidate(view) };
                return;
            };
            let s = drawn
                .upgrade()
                .and_then(|state| state.try_borrow().ok().map(|st| st.scale_factor))
                .unwrap_or(1.0);
            unsafe {
                ng_platform_canvas_invalidate_rect(
                    view,
                    r.x * s,
                    r.y * s,
                    r.width * s,
                    r.height * s,
                );
            }
        });

        let canvas = Self {
            handle,
            state,
            renderer: Rc::clone(&renderer),
            backend,
            interaction_registry,
            #[cfg(feature = "wgpu")]
            surface_handle,
            _cleanup: Rc::new(CanvasCleanup {
                handle: handle_key(handle),
                id,
                renderer,
                native,
                live: AtomicBool::new(true),
                warned_about_mixed_drawing: AtomicBool::new(false),
            }),
        };

        guard.disarm();
        lifecycle::register_native_canvas(&canvas._cleanup);
        register_canvas_state(id, handle_key(handle));
        canvas.register_with_scheduler();
        Ok(canvas)
    }

    /// A ZenGPU canvas drawing on `context`'s device, so textures the app makes there can be drawn
    /// into it with [`DrawingContext::draw_texture`].
    #[cfg(feature = "zengpu")]
    pub fn with_gpu_context(
        size: impl Into<Size<u32>>,
        context: Arc<ZenGpuContext>,
    ) -> AureaResult<Self> {
        let canvas = Self::new(size, RendererBackend::ZenGpu)?;
        canvas.state.borrow_mut().gpu_context = Some(context);
        Ok(canvas)
    }

    /// The device a ZenGPU canvas draws with: the one it was given, or the default device shared by
    /// GPU canvases on this UI thread.
    ///
    /// It changes when the device is lost. A texture of an older context is drawn as nothing:
    /// compare with [`ZenGpuImage::context`](crate::render::ZenGpuImage::context) each frame and
    /// upload again on a mismatch, as [`Self::on_gpu_lost`] shows.
    #[cfg(feature = "zengpu")]
    pub fn gpu_context(&self) -> Option<Arc<ZenGpuContext>> {
        self.state.borrow().gpu_context.clone()
    }

    /// Draws on `context` from the next frame: the renderer on the old one goes first, since a
    /// window takes one surface at a time.
    #[cfg(feature = "zengpu")]
    pub fn set_gpu_context(&self, context: Arc<ZenGpuContext>) {
        *self.renderer.borrow_mut() = None;
        let mut st = self.state.borrow_mut();
        st.gpu_context = Some(context);
        st.gpu_context_default = false;
        st.redraw_all();
        drop(st);
        FrameScheduler::schedule_canvas(self.handle);
    }

    /// Asks `handler` for a context to draw on once this canvas's device is lost, after a driver
    /// reset or a GPU being removed.
    /// Returning `None`, like having no handler, reopens the device the canvas had;
    /// [`Self::no_gpu_recovery`] stops that.
    ///
    /// Textures the app made on the lost context are drawn as nothing. Upload them again when
    /// their context is no longer the canvas's:
    ///
    /// ```rust,no_run
    /// # use std::sync::Arc;
    /// # use aurea::render::{Canvas, Image, Sampling, ZenGpuImage};
    /// # fn f(canvas: &Canvas, art: &Image, image: &mut ZenGpuImage) -> Option<()> {
    /// canvas.on_gpu_lost(|lost| lost.reopen().ok().map(Arc::new));
    /// // each frame, before drawing `image.texture()`
    /// let context = canvas.gpu_context()?;
    /// if !Arc::ptr_eq(image.context(), &context) {
    ///     *image = context.upload_image(art, Sampling::Smooth).ok()?;
    /// }
    /// # Some(())
    /// # }
    /// ```
    #[cfg(feature = "zengpu")]
    pub fn on_gpu_lost(
        &self,
        handler: impl FnMut(&Arc<ZenGpuContext>) -> Option<Arc<ZenGpuContext>> + 'static,
    ) {
        self.state.borrow_mut().gpu_lost = Some(Box::new(handler));
    }

    /// Stops a lost device being reopened: the canvas keeps no context unless an
    /// [`Self::on_gpu_lost`] handler gives it one.
    #[cfg(feature = "zengpu")]
    pub fn no_gpu_recovery(&self) {
        self.state.borrow_mut().gpu_no_recovery = true;
    }

    /// This canvas's identity, for as long as the process runs.
    pub fn id(&self) -> CanvasId {
        self._cleanup.id
    }

    fn warn_if_also_retained(&self) {
        if self.state.borrow().draw_callback.is_none() {
            return;
        }
        if self
            ._cleanup
            .warned_about_mixed_drawing
            .swap(true, Ordering::AcqRel)
        {
            return;
        }
        log::warn!(
            "Canvas::draw called on a canvas that also has a draw callback. Both paint the same buffer and the scheduler re-runs the callback on its own, so the two will take turns and the region will flicker. Use one or the other for a given canvas."
        );
    }

    /// Runs `f` with the pixels this canvas last drew, as `0xAARRGGBB` words.
    pub fn with_frame_pixels<R>(&self, f: impl FnOnce(&[u32], u32, u32) -> R) -> Option<R> {
        let guard = self.renderer.try_borrow().ok()?;
        let frame = guard.as_ref()?.frame_output()?;
        Some(f(frame.words(), frame.width, frame.height))
    }

    /// Sets the drawing callback, retained-mode style. It runs once on the next frame without a
    /// request, so a canvas shown with a callback draws its first frame by itself; after that it
    /// runs when something asks for a redraw.
    pub fn set_draw_callback<F>(&self, callback: F) -> AureaResult<()>
    where
        F: FnMut(&mut dyn DrawingContext) -> AureaResult<()> + 'static,
    {
        self.ensure_live()?;
        {
            let mut st = self.state.borrow_mut();
            st.draw_callback = Some(Rc::new(RefCell::new(callback)));
            st.needs_redraw = true;
        }
        self.invalidate_all();
        Ok(())
    }

    /// Has `painter` draw this canvas, in place of any draw callback.
    ///
    /// # Errors
    ///
    /// As [`Self::set_draw_callback`].
    pub fn set_painter(&self, mut painter: Box<dyn Painter>) -> AureaResult<()> {
        let id = self.id();
        self.set_draw_callback(move |ctx| {
            painter.paint(ctx)?;
            if painter.animating() {
                request_canvas_redraw(id);
            }
            Ok(())
        })
    }

    /// [`Self::set_draw_callback`] with the window too, so the callback needn't keep a `Weak` to
    /// reach it: for its scale, title or size. It stops drawing once the window is gone.
    pub fn set_window_draw_callback<F>(
        &self,
        window: &Rc<Window>,
        mut callback: F,
    ) -> AureaResult<()>
    where
        F: FnMut(&Window, &mut dyn DrawingContext) -> AureaResult<()> + 'static,
    {
        let window = Rc::downgrade(window);
        self.set_draw_callback(move |ctx| match window.upgrade() {
            Some(window) => callback(&window, ctx),
            None => Ok(()),
        })
    }

    /// Draws a frame now with `draw_fn`, over what was invalidated or else the whole canvas. Use it
    /// instead of [`Self::set_draw_callback`] when the app draws on its own schedule.
    pub fn draw<F>(&mut self, draw_fn: F) -> AureaResult<()>
    where
        F: FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    {
        let driver = self.ready()?;
        self.warn_if_also_retained();
        let damage = {
            let mut st = self.state.borrow_mut();
            let whole = super::Rect::new(0.0, 0.0, st.width as f32, st.height as f32);
            st.damage.take().unwrap_or(whole)
        };
        driver.paint(Some(damage), draw_fn)
    }

    /// Set background color.
    pub fn set_background_color(&self, color: Color) {
        let changed = {
            let mut st = self.state.borrow_mut();
            if st.background_color == color {
                false
            } else {
                st.background_color = color;
                true
            }
        };
        if changed {
            self.invalidate_all();
        }
    }

    /// Get background color.
    pub fn background_color(&self) -> Color {
        self.state.borrow().background_color
    }

    /// Runs `tick` once per frame and redraws the canvas afterwards, repainting only what changed.
    /// Stops once `tick` returns false or the canvas is dropped.
    ///
    /// ```rust,no_run
    /// # use aurea::render::{Canvas, RendererBackend};
    /// # use std::time::Duration;
    /// # fn main() -> aurea::AureaResult<()> {
    /// let mut window = aurea::Window::new("Fade", (400, 300))?;
    /// let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
    /// // Draw the frame here; it runs again after each `on_frame` tick.
    /// canvas.set_draw_callback(|_ctx| Ok(()))?;
    /// let mut elapsed = Duration::ZERO;
    /// canvas.on_frame(move |info| {
    ///     elapsed += info.delta;
    ///     elapsed < Duration::from_secs(2)
    /// });
    /// window.set_content(canvas)?;
    /// window.run()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_frame<F>(&self, tick: F) -> TickerId
    where
        F: FnMut(FrameInfo) -> bool + Send + 'static,
    {
        FrameScheduler::register_ticker(frame_ticker(self.id(), tick))
    }

    /// Add damage to the canvas (called when content changes).
    pub fn add_damage(&self, rect: super::Rect) {
        self.state.borrow_mut().damage.add(rect);
    }

    /// Mark the entire canvas as damaged and schedule a redraw.
    pub fn invalidate_all(&self) {
        if self.ensure_live().is_err() {
            return;
        }
        self.state.borrow_mut().redraw_all();
        FrameScheduler::schedule_canvas(self.handle);
    }

    /// Redraws now if a redraw was asked for.
    pub fn redraw_if_needed(&mut self) -> AureaResult<()> {
        if !self.state.borrow_mut().take_redraw() {
            return Ok(());
        }
        self.ready()?.render()
    }

    /// Invalidates the whole canvas.
    pub fn invalidate(&self) {
        self.invalidate_all();
    }

    /// Invalidate a specific rectangle.
    pub fn invalidate_rect(&self, rect: super::Rect) {
        if self.ensure_live().is_err() {
            return;
        }
        {
            let mut st = self.state.borrow_mut();
            st.damage.add(rect);
            st.needs_redraw = true;
        }
        FrameScheduler::schedule_canvas(self.handle);
    }

    /// Width of the canvas.
    pub fn width(&self) -> u32 {
        self.size().width
    }
    /// Height of the canvas.
    pub fn height(&self) -> u32 {
        self.size().height
    }

    /// Old name for [`Self::on_frame`].
    #[deprecated(since = "0.1.0", note = "use `Canvas::on_frame`, which does the same")]
    pub fn animate<F>(&self, ticker: F) -> TickerId
    where
        F: FnMut(FrameInfo) -> bool + Send + 'static,
    {
        self.on_frame(ticker)
    }

    /// Display scale factor of the canvas.
    pub fn scale_factor(&self) -> f32 {
        self.state.borrow().scale_factor
    }

    /// Sets the click callback for `id`. It never runs, because no drawing call marks a shape with
    /// an id. For clicks use the widgets of [`crate::ui`], or
    /// [`WindowEvent::MouseButton`](crate::WindowEvent::MouseButton).
    #[deprecated(
        since = "0.2.0",
        note = "never fires for drawn shapes; use `aurea::ui` widgets or `Window::on_event`"
    )]
    pub fn on_click(&self, id: InteractiveId, callback: ClickCallback) -> AureaResult<()> {
        self.interaction_registry.register_click(id, callback);
        Ok(())
    }

    /// Sets the hover callback for `id`. It never runs, as [`on_click`](Self::on_click).
    #[deprecated(
        since = "0.2.0",
        note = "never fires for drawn shapes; use `aurea::ui` widgets or `Window::on_event`"
    )]
    pub fn on_hover(&self, id: InteractiveId, callback: HoverCallback) -> AureaResult<()> {
        self.interaction_registry.register_hover(id, callback);
        Ok(())
    }

    /// Looks for a click callback at `(x, y)`, for [`on_click`](Self::on_click).
    #[deprecated(
        since = "0.2.0",
        note = "never fires for drawn shapes; use `aurea::ui` widgets or `Window::on_event`"
    )]
    pub fn handle_click(&self, x: f32, y: f32) -> AureaResult<()> {
        self.route_pointer(x, y, false)
    }

    /// Looks for a hover callback at `(x, y)`, for [`on_hover`](Self::on_hover).
    #[deprecated(
        since = "0.2.0",
        note = "never fires for drawn shapes; use `aurea::ui` widgets or `Window::on_event`"
    )]
    pub fn handle_hover(&self, x: f32, y: f32) -> AureaResult<()> {
        self.route_pointer(x, y, true)
    }

    /// Hands a pointer at canvas point `x, y` to the shapes the last frame drew; nothing while a
    /// frame is being drawn.
    fn route_pointer(&self, x: f32, y: f32, hover: bool) -> AureaResult<()> {
        let sf = self.scale_factor();
        let point = Point::new(x * sf, y * sf);
        let Ok(slot) = self.renderer.try_borrow() else {
            return Ok(());
        };
        let Some(list) = slot.as_ref().and_then(|r| r.display_list()) else {
            return Ok(());
        };
        if hover {
            self.interaction_registry.handle_hover(list, point)
        } else {
            self.interaction_registry.handle_click(list, point)
        }
    }
}

impl Element for Canvas {
    fn native(&self) -> &NativeElement {
        &self._cleanup.native
    }
}

#[cfg(test)]
mod size_limits {
    use super::{Canvas, RendererBackend};
    use crate::AureaError;

    #[test]
    fn a_side_past_the_limit_is_refused_before_any_view_is_made() {
        for size in [(16_385, 1), (1, u32::MAX)] {
            let made = Canvas::new(size, RendererBackend::Cpu);
            assert!(matches!(made, Err(AureaError::RenderingFailed)));
        }
    }
}

#[cfg(test)]
mod tests {

    #[cfg(all(test, feature = "zengpu"))]
    mod gpu {
        use super::super::*;
        use crate::Window;
        #[cfg(not(target_vendor = "apple"))]
        use std::cell::Cell;

        #[test]
        #[ignore = "creates native elements; run with --ignored"]
        fn zengpu_renderer_waits_for_canvas_attachment() {
            let _window = Window::new("deferred GPU canvas", (100, 100)).unwrap();
            let canvas = Canvas::new((64, 64), RendererBackend::ZenGpu).unwrap();

            assert!(canvas.renderer.borrow().is_none());
            assert!(!canvas.driver().ensure_renderer().unwrap());
            assert!(canvas.renderer.borrow().is_none());
        }

        #[test]
        #[ignore = "creates native elements; run with --ignored"]
        fn an_explicit_cpu_canvas_has_no_fallback() {
            let _window = Window::new("cpu canvas", (100, 100)).unwrap();
            let canvas = Canvas::new((64, 64), RendererBackend::Cpu).unwrap();
            assert_eq!(canvas.gpu_fallback(), None);
        }

        #[test]
        #[ignore = "creates native elements; run with --ignored"]
        fn a_canvas_waiting_for_its_device_says_the_cpu_draws() {
            let _window = Window::new("warming GPU canvas", (100, 100)).unwrap();
            let canvas = Canvas::new_preferring_gpu((300, 300)).unwrap();
            assert!(
                canvas.state.borrow().gpu_warmup.is_some(),
                "a new thread opens its device"
            );
            assert_eq!(canvas.backend(), RendererBackend::Cpu);
        }

        #[test]
        #[ignore = "creates native elements; run with --ignored"]
        fn cpu_settings_reach_the_cpu_renderer_a_gpu_canvas_makes_later() {
            use aurea_render::{Paint, Rect};
            let _window = Window::new("warming GPU canvas", (100, 100)).unwrap();
            let canvas = Canvas::new_preferring_gpu((300, 300)).unwrap();
            canvas.set_blend_space(BlendSpace::Srgb).unwrap();
            canvas.set_cpu_threads(Some(1)).unwrap();
            assert!(canvas.driver().ensure_renderer().unwrap());
            let mut slot = canvas.renderer.borrow_mut();
            let renderer = slot.as_mut().expect("the cpu draws while the device opens");
            let mut ctx = renderer.begin_frame().unwrap();
            ctx.clear(Color::rgb(0, 0, 0)).unwrap();
            let half = Paint::new().color(Color::rgba(255, 255, 255, 128));
            ctx.draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &half).unwrap();
            drop(ctx);
            renderer.end_frame().unwrap();
            let pixel = renderer.frame_output().unwrap().words()[0];
            assert_eq!(pixel & 0xFF, 128, "mixed in sRGB: {pixel:#x}");
        }

        #[cfg(not(target_vendor = "apple"))]
        #[test]
        #[ignore = "creates native elements and needs a GPU; run with --ignored"]
        fn a_lost_context_is_replaced() {
            let Ok(lost) = ZenGpuContext::new() else {
                eprintln!("skipping GPU context replacement: no compatible adapter");
                return;
            };
            let _window = Window::new("GPU context replacement", (100, 100)).unwrap();
            let lost = Arc::new(lost);
            let canvas = Canvas::with_gpu_context((64, 64), Arc::clone(&lost)).unwrap();
            lost.device().simulate_loss();
            driver::replace_lost_context(&canvas.state);
            let reopened = canvas.gpu_context().unwrap();
            assert!(!Arc::ptr_eq(&reopened, &lost) && !reopened.is_lost());
            assert_eq!(reopened.adapter_uuid(), lost.adapter_uuid(), "same GPU");

            let given = Arc::new(ZenGpuContext::new().unwrap());
            let handed = Arc::clone(&given);
            let asked = Rc::new(Cell::new(0));
            let count = Rc::clone(&asked);
            canvas.on_gpu_lost(move |_| {
                count.set(count.get() + 1);
                Some(Arc::clone(&handed))
            });
            reopened.device().simulate_loss();
            driver::replace_lost_context(&canvas.state);
            assert!(Arc::ptr_eq(&canvas.gpu_context().unwrap(), &given));
            assert_eq!(asked.get(), 1);
            driver::replace_lost_context(&canvas.state);
            assert_eq!(asked.get(), 1, "a live context is left alone");

            let installed = Arc::new(ZenGpuContext::new().unwrap());
            let handed = Arc::clone(&installed);
            let state = Rc::downgrade(&canvas.state);
            canvas.on_gpu_lost(move |_| {
                state.upgrade().unwrap().borrow_mut().gpu_context = Some(Arc::clone(&handed));
                None
            });
            given.device().simulate_loss();
            driver::replace_lost_context(&canvas.state);
            assert!(Arc::ptr_eq(&canvas.gpu_context().unwrap(), &installed));
        }

        #[cfg(not(target_vendor = "apple"))]
        #[test]
        #[ignore = "creates native canvases and needs a GPU; run with --ignored"]
        fn default_canvases_share_their_replacement_after_device_loss() {
            let Ok(context) = backend::default_gpu_context(None) else {
                return;
            };
            let _window = Window::new("shared default GPU recovery", (100, 100)).unwrap();
            let first = Canvas::with_gpu_context((32, 32), Arc::clone(&context)).unwrap();
            let second = Canvas::with_gpu_context((32, 32), Arc::clone(&context)).unwrap();
            first.state.borrow_mut().gpu_context_default = true;
            second.state.borrow_mut().gpu_context_default = true;
            context.device().simulate_loss();
            driver::replace_lost_context(&first.state);
            driver::replace_lost_context(&second.state);
            let replacement = first.gpu_context().unwrap();
            assert!(Arc::ptr_eq(&replacement, &second.gpu_context().unwrap()));
            assert!(!replacement.is_lost());
            assert!(first.state.borrow().gpu_context_default);
            assert!(second.state.borrow().gpu_context_default);
        }
    }

    // Repaint behaviour of a live canvas inside a real window.

    use crate::elements::{Axis, Stack};
    use crate::render::{Canvas, Color, DrawingContext, Paint, PaintStyle, Rect, RendererBackend};
    use crate::{AureaResult, Container, Window};
    use aurea_runtime::FrameScheduler;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    const BG: Color = Color {
        r: 240,
        g: 240,
        b: 240,
        a: 255,
    };

    fn paint_a_square(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
        let fill = Paint::new()
            .color(Color::rgb(100, 150, 200))
            .style(PaintStyle::Fill);
        ctx.draw_rect(Rect::new(10.0, 10.0, 100.0, 100.0), &fill)
    }

    fn drawn_pixels(canvas: &Canvas) -> usize {
        let bg = (u32::from(BG.a) << 24)
            | (u32::from(BG.r) << 16)
            | (u32::from(BG.g) << 8)
            | u32::from(BG.b);
        canvas
            .with_frame_pixels(|pixels, _, _| pixels.iter().filter(|&&p| p != bg).count())
            .unwrap_or(0)
    }

    fn settle(window: &Window) -> AureaResult<()> {
        for _ in 0..20 {
            window.poll_events();
            window.process_frames()?;
            sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Polls until the canvas has its allocated `want` size, or two seconds pass. GTK first gives
    /// a 1x1 allocation.
    fn settle_to(window: &Window, canvas: &Canvas, want: (u32, u32)) -> AureaResult<()> {
        let until = Instant::now() + Duration::from_secs(2);
        while canvas.size() != want && Instant::now() < until {
            window.poll_events();
            window.process_frames()?;
            sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn window_with_canvas(title: &str) -> AureaResult<(Window, Canvas)> {
        let mut window = Window::new(title, (400, 300))?;
        let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
        canvas.set_background_color(BG);
        let mut layout = Stack::new(Axis::Column)?;
        layout.add(canvas.clone())?;
        window.set_content(layout)?;
        window.show();
        settle(&window)?;
        Ok((window, canvas))
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn retained_draw_survives_the_layout_resize() -> AureaResult<()> {
        let mut window = Window::new("retained", (400, 300))?;
        let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
        canvas.set_background_color(BG);
        canvas.set_draw_callback(paint_a_square)?;

        let mut layout = Stack::new(Axis::Column)?;
        layout.add(canvas.clone())?;
        window.set_content(layout)?;
        window.show();

        for _ in 0..3 {
            window.poll_events();
            window.process_frames()?;
        }
        settle_to(&window, &canvas, (400, 300))?;

        assert!(
            drawn_pixels(&canvas) > 1000,
            "retained canvas went blank after the window resized it"
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn no_frame_is_drawn_before_the_canvas_has_its_size() -> AureaResult<()> {
        let mut window = Window::new("first frame", (600, 400))?;
        let canvas = Canvas::new((600, 400), RendererBackend::Cpu)?;
        use std::{cell::RefCell, rc::Rc};
        let sizes = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&sizes);
        canvas.set_draw_callback(move |ctx| {
            seen.borrow_mut().push((ctx.width(), ctx.height()));
            Ok(())
        })?;
        let mut layout = Stack::new(Axis::Column)?;
        layout.add(canvas.clone())?;
        window.set_content(layout)?;
        window.show();
        settle(&window)?;
        let sizes = sizes.borrow();
        assert!(!sizes.is_empty(), "nothing was drawn");
        assert!(
            sizes.iter().all(|&(width, height)| width > 1 && height > 1),
            "{sizes:?}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn invalidate_keeps_immediate_mode_pixels() -> AureaResult<()> {
        let (window, mut canvas) = window_with_canvas("immediate")?;

        canvas.draw(paint_a_square)?;
        let before = drawn_pixels(&canvas);
        assert!(before > 1000, "immediate draw produced nothing");

        canvas.invalidate_all();
        for _ in 0..3 {
            window.poll_events();
            window.process_frames()?;
        }

        assert_eq!(
            drawn_pixels(&canvas),
            before,
            "invalidate_all wiped an immediate-mode canvas"
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn on_frame_keeps_the_draw_callback_running() -> AureaResult<()> {
        let (window, canvas) = window_with_canvas("on_frame")?;

        let draws = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&draws);
        canvas.set_draw_callback(move |ctx| {
            counter.fetch_add(1, Ordering::Relaxed);
            let n = counter.load(Ordering::Relaxed) % 40;
            let fill = Paint::new()
                .color(Color::rgb(100, 150, 200))
                .style(PaintStyle::Fill);
            ctx.draw_rect(Rect::new(n as f32, 10.0, 20.0, 20.0), &fill)
        })?;

        let ticks = Arc::new(AtomicUsize::new(0));
        let tick_counter = Arc::clone(&ticks);
        let ticker = canvas.on_frame(move |_| {
            tick_counter.fetch_add(1, Ordering::Relaxed);
            true
        });

        for _ in 0..4 {
            window.poll_events();
            window.process_frames()?;
        }
        FrameScheduler::unregister_ticker(ticker);

        assert!(
            ticks.load(Ordering::Relaxed) >= 3,
            "the ticker should run each frame"
        );
        assert!(
            draws.load(Ordering::Relaxed) >= 3,
            "the canvas redrew {} time(s); a ticker alone leaves it at 1",
            draws.load(Ordering::Relaxed)
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn on_frame_stops_when_it_returns_false() -> AureaResult<()> {
        let (window, canvas) = window_with_canvas("on_frame stop")?;
        canvas.set_draw_callback(|_| Ok(()))?;

        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&ticks);
        canvas.on_frame(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            false
        });

        for _ in 0..4 {
            window.poll_events();
            window.process_frames()?;
        }

        assert_eq!(
            ticks.load(Ordering::Relaxed),
            1,
            "it should run once and stop"
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates native widgets; run with --ignored"]
    fn canvas_clones_free_once() -> AureaResult<()> {
        let _window = Window::new("canvas clones", (300, 200))?;

        for _ in 0..100 {
            let canvas = Canvas::new((64, 64), RendererBackend::Cpu)?;
            let a = canvas.clone();
            let b = canvas.clone();
            drop(canvas);
            drop(a);
            drop(b);
        }
        Ok(())
    }

    #[test]
    #[ignore = "creates native elements; run with --ignored"]
    fn a_draw_callback_can_capture_its_own_canvas() -> AureaResult<()> {
        use std::cell::Cell;
        use std::rc::Rc;

        let mut window = Window::new("capture", (300, 200))?;
        let canvas = Canvas::new((300, 200), RendererBackend::Cpu)?;
        canvas.set_background_color(BG);

        let frames = Rc::new(Cell::new(0usize));
        let counted = Rc::clone(&frames);
        let for_callback = canvas.clone();

        canvas.set_draw_callback(move |ctx| {
            counted.set(counted.get() + 1);
            let w = for_callback.size().width;
            paint_a_square(ctx)?;
            ctx.draw_rect(
                Rect::new(0.0, 0.0, w as f32 / 4.0, 4.0),
                &Paint::new().color(Color::rgb(200, 120, 60)),
            )
        })?;

        let mut layout = Stack::new(Axis::Column)?;
        layout.add(canvas.clone())?;
        window.set_content(layout)?;
        window.show();

        for _ in 0..3 {
            window.poll_events();
            window.process_frames()?;
        }
        settle_to(&window, &canvas, (300, 200))?;

        assert!(frames.get() > 0, "the callback never ran");
        assert!(drawn_pixels(&canvas) > 1000, "and it drew nothing");
        Ok(())
    }
}
