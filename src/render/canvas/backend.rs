//! Making the renderer a canvas draws with, when it has none yet.

use std::cell::RefCell;
#[cfg(feature = "zengpu")]
use std::mem;
use std::os::raw::c_void;

use crate::AureaError;
use crate::AureaResult;
#[cfg(feature = "zengpu")]
use crate::ffi::*;
#[cfg(all(
    feature = "zengpu",
    feature = "ui-video",
    any(target_os = "android", target_os = "ios")
))]
use crate::gpu_ready;
#[cfg(all(feature = "zengpu", target_os = "macos"))]
use crate::platform::handles::NativeWindowHandle;
#[cfg(all(feature = "zengpu", not(target_os = "macos")))]
use crate::platform::handles::native_handle_from_canvas_ptr;
#[cfg(feature = "zengpu")]
use crate::platform::zengpu::window_handles;
use aurea_render::RendererBackend;
#[cfg(feature = "zengpu")]
use aurea_render::{
    BlendSpace, CpuRasterizer, PresentMode, Renderer, Surface, ZenGpuContext, ZenGpuRenderer,
    internal::PreparedPipelines,
};
#[cfg(feature = "zengpu")]
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
#[cfg(feature = "zengpu")]
use std::thread;

#[cfg(feature = "zengpu")]
use super::fallback::GpuFallback;
#[cfg(all(feature = "zengpu", feature = "ui-video"))]
use super::fallback::{RendererChoice, renderer_choice};
#[cfg(feature = "zengpu")]
use super::lifecycle::request_canvas_redraw;
#[cfg(feature = "zengpu")]
use super::state::CanvasId;
#[cfg(feature = "zengpu")]
use zengpu::hal::WindowHandles;

#[cfg(feature = "zengpu")]
use super::state::surface_info;
use super::state::{CanvasState, RendererSlot};

#[cfg(feature = "zengpu")]
thread_local! {
    static DEFAULT_GPU_CONTEXT: RefCell<Weak<ZenGpuContext>> = const { RefCell::new(Weak::new()) };
    static WARMUP: RefCell<Option<Arc<GpuWarmup>>> = const { RefCell::new(None) };
}

/// The default device opening on a worker thread, with its window pipelines, so GPU canvases
/// draw on the CPU meanwhile instead of holding up the first frame.
#[cfg(feature = "zengpu")]
#[derive(Default)]
pub(crate) struct GpuWarmup {
    /// The device and its pipelines once open, `None` when no device opened.
    ready: OnceLock<Option<(Arc<ZenGpuContext>, Option<PreparedPipelines>)>>,
    /// Why no device opened, set before `ready`.
    error: OnceLock<String>,
    /// Canvases to redraw once it is.
    waiting: Mutex<Vec<CanvasId>>,
    started: OnceLock<()>,
}

#[cfg(feature = "zengpu")]
impl GpuWarmup {
    /// Starts opening the device on a worker, once. Waits for the first frame: opening loads the
    /// driver's libraries, which would hold up the UI thread loading its own.
    pub(super) fn start(self: &Arc<Self>) {
        self.started.get_or_init(|| {
            let worker = Arc::clone(self);
            let spawned = thread::Builder::new()
                .name("aurea-gpu-open".into())
                .spawn(move || worker.open());
            if spawned.is_err() {
                self.open();
            }
        });
    }

    fn open(&self) {
        let opened = ZenGpuContext::new()
            .inspect_err(|e| {
                log::warn!("no gpu device: {e}");
                let _ = self.error.set(e.to_string());
            })
            .ok()
            .map(|context| {
                let context = Arc::new(context);
                let pipelines = context.prepare_window_pipelines().ok();
                (context, pipelines)
            });
        let _ = self.ready.set(opened);
        let waiting = mem::take(&mut *self.waiting.lock().unwrap_or_else(PoisonError::into_inner));
        for id in waiting {
            request_canvas_redraw(id);
        }
    }

    /// The device once open, without waiting. `Some(None)` when none opened.
    fn device(&self) -> Option<Option<Arc<ZenGpuContext>>> {
        self.ready
            .get()
            .map(|opened| opened.as_ref().map(|(context, _)| Arc::clone(context)))
    }

    /// The device, waiting for it to open. `None` when none opened.
    #[cfg(feature = "ui-video")]
    fn device_when_open(&self) -> Option<Arc<ZenGpuContext>> {
        let opened = self.ready.wait().as_ref();
        opened.map(|(context, _)| Arc::clone(context))
    }

    /// Redraws canvas `id` once the device is open.
    fn redraw_when_open(&self, id: CanvasId) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(id);
        // it may have opened before `id` was listed
        if self.ready.get().is_some() {
            request_canvas_redraw(id);
        }
    }
}

/// This UI thread's device warm-up, made on the first ask and started by the first frame, or
/// `None` once its device is in use.
#[cfg(feature = "zengpu")]
pub(super) fn gpu_warmup() -> Option<Arc<GpuWarmup>> {
    if DEFAULT_GPU_CONTEXT.with(|slot| slot.borrow().strong_count() > 0) {
        return None;
    }
    Some(WARMUP.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(warmup) = &*slot {
            return Arc::clone(warmup);
        }
        let warmup = Arc::new(GpuWarmup::default());
        *slot = Some(Arc::clone(&warmup));
        warmup
    }))
}

#[cfg(feature = "zengpu")]
pub(super) fn default_gpu_context() -> AureaResult<Arc<ZenGpuContext>> {
    DEFAULT_GPU_CONTEXT.with(|slot| {
        let context = slot.borrow().upgrade();
        if let Some(context) = context {
            if !context.is_lost() {
                return Ok(context);
            }
            if let Ok(context) = context.replacement() {
                *slot.borrow_mut() = Arc::downgrade(&context);
                return Ok(context);
            }
        }
        // a device still opening is the default one: wait for it rather than open another
        let warming = WARMUP.with(|warm| warm.borrow().clone());
        if let Some(warmup) = warming
            && let Some((context, _)) = {
                warmup.start();
                warmup.ready.wait()
            }
            && !context.is_lost()
        {
            let context = Arc::clone(context);
            *slot.borrow_mut() = Arc::downgrade(&context);
            return Ok(context);
        }
        let context = Arc::new(ZenGpuContext::new()?);
        *slot.borrow_mut() = Arc::downgrade(&context);
        Ok(context)
    })
}

/// The default device after `lost`, which was it.
#[cfg(feature = "zengpu")]
pub(super) fn replace_default(lost: &ZenGpuContext) -> AureaResult<Arc<ZenGpuContext>> {
    let context = lost.replacement()?;
    DEFAULT_GPU_CONTEXT.with(|slot| *slot.borrow_mut() = Arc::downgrade(&context));
    Ok(context)
}

/// The default device of a UI thread, for another thread to take.
#[cfg(all(feature = "zengpu", feature = "ui-video"))]
#[derive(Clone)]
pub(crate) enum DefaultGpu {
    Open(Arc<ZenGpuContext>),
    Opening(Arc<GpuWarmup>),
}

#[cfg(all(feature = "zengpu", feature = "ui-video"))]
impl DefaultGpu {
    /// That of this thread. `None` when the GPU is switched off.
    pub(crate) fn of_this_thread() -> Option<Self> {
        if renderer_choice() == RendererChoice::Cpu {
            return None;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if let Some(context) = gpu_ready::current() {
            return Some(Self::Open(context));
        }
        let open = DEFAULT_GPU_CONTEXT.with(|slot| slot.borrow().upgrade());
        open.map(Self::Open)
            .or_else(|| gpu_warmup().map(Self::Opening))
    }

    /// The device, waiting for it to open. `None` when none does.
    pub(crate) fn wait(self) -> Option<Arc<ZenGpuContext>> {
        match self {
            Self::Open(context) => Some(context),
            Self::Opening(warmup) => {
                warmup.start();
                warmup.device_when_open()
            }
        }
    }
}

#[cfg(feature = "zengpu")]
pub(super) fn ensure_canvas_renderer(
    id: CanvasId,
    handle: *mut c_void,
    state: &RefCell<CanvasState>,
    renderer: &RendererSlot,
    backend: RendererBackend,
) -> AureaResult<bool> {
    let has_renderer = renderer
        .try_borrow()
        .map_err(|_| AureaError::RenderingFailed)?
        .is_some();
    // a renderer made off this thread takes over once it is done
    let building = state.borrow().gpu_build.clone();
    if let Some(build) = building {
        let Some(made) = build.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return Ok(true);
        };
        state.borrow_mut().gpu_build = None;
        return take_over(id, handle, state, renderer, has_renderer, made);
    }
    let warming = state.borrow().gpu_warmup.clone();
    if let Some(warmup) = warming {
        match warmup.device() {
            // the CPU draws until the device is open
            None => {
                if !has_renderer {
                    warmup.redraw_when_open(id);
                    *renderer.borrow_mut() = Some(cpu_renderer(handle, state)?);
                }
                return Ok(true);
            }
            Some(opened) => {
                let mut st = state.borrow_mut();
                st.gpu_warmup = None;
                let Some(context) = opened else {
                    let message = warmup.error.get().cloned().unwrap_or_default();
                    st.fall_back(GpuFallback::NoDevice(message));
                    drop(st);
                    if !has_renderer {
                        *renderer.borrow_mut() = Some(cpu_renderer(handle, state)?);
                    }
                    return Ok(true);
                };
                DEFAULT_GPU_CONTEXT.with(|slot| *slot.borrow_mut() = Arc::downgrade(&context));
                st.gpu_context = Some(context);
                st.gpu_context_default = true;
            }
        }
    } else if has_renderer {
        return Ok(true);
    }
    if backend != RendererBackend::ZenGpu {
        return Ok(false);
    }

    let window = unsafe { ng_platform_canvas_get_window(handle) };
    if window.is_null() || unsafe { ng_platform_canvas_get_native_handle(handle) }.is_null() {
        return Ok(false);
    }

    // While the CPU draws, the slow surface and swap chain are made on a worker. Not on Apple
    // systems, where the Metal layer belongs to the main thread.
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    if has_renderer {
        let parts = match gpu_parts(handle, state) {
            Ok(parts) => parts,
            Err(failed) => {
                return take_over(id, handle, state, renderer, has_renderer, Err(failed));
            }
        };
        let build = GpuBuild::default();
        let worker = Arc::clone(&build);
        let spawned = thread::Builder::new()
            .name("aurea-gpu-surface".into())
            .spawn(move || {
                let made = parts.make();
                *worker.lock().unwrap_or_else(PoisonError::into_inner) = Some(made);
                request_canvas_redraw(id);
            });
        if spawned.is_ok() {
            state.borrow_mut().gpu_build = Some(build);
            return Ok(true);
        }
    }
    let made = make_gpu_renderer(handle, state);
    take_over(id, handle, state, renderer, has_renderer, made)
}

/// A window renderer being made on a worker, there once it is done.
#[cfg(feature = "zengpu")]
pub(crate) type GpuBuild = Arc<Mutex<Option<Made>>>;

/// A window renderer, or the error and the reason it could not be made.
#[cfg(feature = "zengpu")]
type Made = Result<ZenGpuRenderer, (AureaError, GpuFallback)>;

/// Puts a newly made GPU renderer in place of the CPU one, or keeps drawing on the CPU when it
/// could not be made and the canvas falls back.
#[cfg(feature = "zengpu")]
fn take_over(
    id: CanvasId,
    handle: *mut c_void,
    state: &RefCell<CanvasState>,
    renderer: &RendererSlot,
    has_renderer: bool,
    made: Made,
) -> AureaResult<bool> {
    match made {
        Ok(mut gpu) => {
            tune(&mut gpu, state)?;
            // finished mips redraw the canvas, even when the loop sleeps
            gpu.set_waker(Arc::new(move || request_canvas_redraw(id)));
            let mut st = state.borrow_mut();
            st.gpu_fallback = None;
            if mem::take(&mut st.on_cpu) {
                unsafe { ng_platform_canvas_set_gpu_owned(handle, 1) };
                st.redraw_all();
            }
            drop(st);
            *renderer.borrow_mut() = Some(Box::new(gpu));
            // the device is in use: the warm-up's pipelines may go
            WARMUP.with(|slot| slot.borrow_mut().take());
        }
        Err((_, reason)) if state.borrow().gpu_falls_back => {
            state.borrow_mut().fall_back(reason);
            if !has_renderer {
                *renderer.borrow_mut() = Some(cpu_renderer(handle, state)?);
            }
        }
        Err((e, _)) => return Err(e),
    }
    Ok(true)
}

/// The CPU rasterizer a GPU canvas falls back to, sized as the canvas last was.
#[cfg(feature = "zengpu")]
fn cpu_renderer(
    handle: *mut c_void,
    state: &RefCell<CanvasState>,
) -> AureaResult<Box<dyn Renderer>> {
    let mut st = state.borrow_mut();
    let mut cpu = CpuRasterizer::with_size((st.width.max(1), st.height.max(1)));
    cpu.set_threads(st.cpu_threads);
    cpu.set_blend_space(st.blend_space);
    cpu.init(
        Surface::Cpu,
        surface_info(
            st.width.max(1),
            st.height.max(1),
            st.scale_factor,
            st.pixels,
        ),
    )?;
    // SAFETY: the canvas is live; its view shows the CPU buffer again from the next publish.
    unsafe { ng_platform_canvas_set_gpu_owned(handle, 0) };
    st.on_cpu = true;
    st.redraw_all();
    Ok(Box::new(cpu))
}

#[cfg(feature = "zengpu")]
fn make_gpu_renderer(handle: *mut c_void, state: &RefCell<CanvasState>) -> Made {
    gpu_parts(handle, state)?.make()
}

/// What a window renderer for the canvas is made from.
#[cfg(feature = "zengpu")]
struct GpuParts {
    handles: WindowHandles,
    context: Arc<ZenGpuContext>,
    /// Logical width, height and scale.
    size: (u32, u32, f32),
}

#[cfg(feature = "zengpu")]
impl GpuParts {
    fn make(self) -> Made {
        let (width, height, scale) = self.size;
        ZenGpuRenderer::with_context(&self.handles, self.context, (width, height), scale).map_err(
            |e| {
                let reason = GpuFallback::Surface(e.to_string());
                (e, reason)
            },
        )
    }
}

/// The canvas's [`GpuParts`]. Settles its device.
#[cfg(feature = "zengpu")]
fn gpu_parts(
    handle: *mut c_void,
    state: &RefCell<CanvasState>,
) -> Result<GpuParts, (AureaError, GpuFallback)> {
    let handles = zengpu_canvas_handles(handle).map_err(|e| {
        let reason = GpuFallback::Surface(e.to_string());
        (e, reason)
    })?;
    let given = state.borrow().gpu_context.clone();
    let context = match given {
        Some(context) => context,
        None => {
            let context = default_gpu_context().map_err(|e| {
                let reason = GpuFallback::NoDevice(e.to_string());
                (e, reason)
            })?;
            let mut st = state.borrow_mut();
            st.gpu_context = Some(Arc::clone(&context));
            st.gpu_context_default = true;
            context
        }
    };
    let st = state.borrow();
    let size = (st.width.max(1), st.height.max(1), st.scale_factor.max(1.0));
    Ok(GpuParts {
        handles,
        context,
        size,
    })
}

/// Gives a new GPU renderer the canvas's settings and its size now, which may have changed while
/// it was made.
#[cfg(feature = "zengpu")]
fn tune(gpu: &mut ZenGpuRenderer, state: &RefCell<CanvasState>) -> AureaResult<()> {
    let st = state.borrow();
    if let Some(limits) = st.gpu_cache_limits {
        gpu.set_gpu_cache_limits(limits);
    }
    gpu.set_gpu_timing_enabled(st.gpu_timing_enabled);
    if st.present_mode != PresentMode::default() {
        gpu.set_present_mode(st.present_mode)?;
    }
    if st.blend_space != BlendSpace::default() {
        gpu.set_blend_space(st.blend_space);
    }
    gpu.configure(surface_info(
        st.width.max(1),
        st.height.max(1),
        st.scale_factor.max(1.0),
        st.pixels,
    ))
}

#[cfg(not(feature = "zengpu"))]
pub(super) fn ensure_canvas_renderer(
    _id: super::state::CanvasId,
    _handle: *mut c_void,
    _state: &RefCell<CanvasState>,
    renderer: &RendererSlot,
    _backend: RendererBackend,
) -> AureaResult<bool> {
    Ok(renderer
        .try_borrow()
        .map_err(|_| AureaError::RenderingFailed)?
        .is_some())
}

#[cfg(feature = "zengpu")]
fn zengpu_canvas_handles(handle: *mut c_void) -> AureaResult<WindowHandles> {
    #[cfg(target_os = "macos")]
    {
        let view = unsafe { ng_platform_canvas_get_native_handle(handle) };
        let native = NativeWindowHandle::MacOS { ns_view: view };
        window_handles(&native)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let native =
            native_handle_from_canvas_ptr(handle).ok_or(AureaError::ElementOperationFailed)?;
        window_handles(&native)
    }
}

#[cfg(all(test, feature = "zengpu"))]
mod tests {
    use super::*;

    #[test]
    fn default_context_is_shared_without_a_permanent_owner() {
        let Ok(first) = default_gpu_context() else {
            return;
        };
        let second = default_gpu_context().expect("same device");
        assert!(Arc::ptr_eq(&first, &second));
        let weak = Arc::downgrade(&first);
        drop(first);
        drop(second);
        assert!(
            weak.upgrade().is_none(),
            "the cache must not keep the GPU alive"
        );
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn shared_context_loss_reopens_once_on_the_same_adapter() {
        let Ok(lost) = default_gpu_context() else {
            return;
        };
        lost.device().simulate_loss();
        let first = replace_default(&lost).expect("replacement");
        let second = default_gpu_context().expect("shared replacement");
        assert!(Arc::ptr_eq(&first, &second));
        assert!(!Arc::ptr_eq(&first, &lost));
        assert!(!first.is_lost());
        assert_eq!(first.adapter_uuid(), lost.adapter_uuid());
    }
}
