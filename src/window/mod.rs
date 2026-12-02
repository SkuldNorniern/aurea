//! A native window: its title, size, content and menu bar, and the events it gets. Make one with
//! [`Window::new`], set its content, then either [`Window::run`] for the platform loop or poll it
//! yourself with [`Window::poll_events`] or [`Window::wait_events`].
//!
//! ```rust,no_run
//! use aurea::{Label, Window};
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let mut window = Window::new("Notes", 640, 480)?;
//! window.set_content(Label::new("Hello")?)?;
//! window.show();
//! window.run()
//! # }
//! ```

pub mod clipboard;
mod close;
#[cfg(feature = "zengpu")]
mod gpu;
mod lifecycle;
mod manager;
pub(crate) mod native;
mod types;

pub use aurea_foundation::{
    EventCallback, GesturePhase, KeyCode, Modifiers, MouseButton, MouseButtons, Occlusion,
    PenPhase, PenSample, PenSampler, PenSampling, PenTapAction, PenTool, PointerKind, ScrollEvent,
    ScrollPhase, ScrollSource, WindowEvent,
};
pub use aurea_runtime::EventQueue;
pub use clipboard::{clipboard_text, set_clipboard_text};
pub use manager::WindowManager;
pub use types::{CursorGrabMode, CursorIcon, WindowId, WindowType};

use crate::dispatch;
use crate::elements::Element;
use crate::ffi::c_title;
use crate::ffi::ng_platform_request_frame;
use crate::ffi::*;
use crate::input::gamepad::{forget_window, watch_window};
use crate::input::pen::{PenSource, pen_source};
use crate::input::{ime, pen, raw};
#[cfg(feature = "wgpu")]
use crate::integration::NativeWindowHandle;
use crate::lifecycle::{
    LifecycleEvent, register_lifecycle_callback, subscribe_lifecycle_callback,
    unregister_lifecycle_callback,
};
use crate::menu::{self, MenuBar};
use std::sync::PoisonError;
mod proxy;

pub use proxy::{WindowClosed, WindowProxy};

use close::CloseFlags;

use crate::image::ClipboardImage;
#[cfg(feature = "wgpu")]
use crate::platform::handles::native_handle_from_window_ptr;
use crate::platform::ui_thread;
use crate::registry::window::{
    dispatch_window_events, process_window_updates, pump_for_reader, register_event_callback,
    register_event_queue, register_update_callback, register_update_callbacks,
    scale_factor_changed, take_unread, unregister_event_callbacks, unregister_event_queue,
    unregister_update_callbacks,
};
use crate::render::{Image, ImageSet, Rect};
use crate::{AureaError, AureaResult};
use aurea_foundation::Capability;
use aurea_foundation::CapabilityChecker;
use aurea_foundation::{DesktopPlatform, Platform};
use aurea_runtime::{DamageRegion, FrameScheduler};
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use std::ptr::null_mut;
use std::{
    ffi::CString,
    os::raw::{c_int, c_void},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex, OnceLock},
    time::Duration,
};

struct PlatformState {
    ready: bool,
    windows: usize,
}

static PLATFORM: LazyLock<Mutex<PlatformState>> = LazyLock::new(|| {
    Mutex::new(PlatformState {
        ready: false,
        windows: 0,
    })
});

pub(crate) fn acquire_platform() -> AureaResult<()> {
    let mut state = PLATFORM.lock().unwrap_or_else(PoisonError::into_inner);
    if !state.ready {
        // claim first, AppKit throws if init runs off the main thread
        ui_thread::claim()?;
        if unsafe { ng_platform_init() } != 0 {
            ui_thread::release();
            return Err(AureaError::PlatformError(1));
        }
        FrameScheduler::set_request_frame_hook(|| {
            unsafe { ng_platform_request_frame() };
        });
        state.ready = true;
    }
    state.windows += 1;
    Ok(())
}

pub(crate) fn release_platform() {
    let mut state = PLATFORM.lock().unwrap_or_else(PoisonError::into_inner);
    state.windows = state.windows.saturating_sub(1);
    if state.windows == 0 && state.ready {
        unsafe { ng_platform_cleanup() };
        state.ready = false;
        ui_thread::release();
    }
}

pub use crate::registry::window::{
    process_all_window_events, process_all_window_updates, push_window_event,
};

use log::{error, info};

/// Where a window sits, to put it back there on the next start: the frame's rect while not
/// maximized, kept while it is, in the platform's screen units (pixels on Windows, points on
/// macOS, GTK's logical pixels on Linux), not [`Window::size`]'s content size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowPlacement {
    /// The frame's left edge.
    pub x: i32,
    /// The frame's top edge.
    pub y: i32,
    /// The frame's width.
    pub width: i32,
    /// The frame's height.
    pub height: i32,
    /// Whether it fills the screen's work area. On macOS: zoomed.
    pub maximized: bool,
    /// Whether it is minimized; [`Window::set_placement`] does not minimize.
    pub minimized: bool,
}

/// A native platform window with menu, content, and event handling.
pub struct Window {
    handle: *mut c_void,
    menu_bar: Option<MenuBar>,
    content: Option<Box<dyn Element>>,
    platform: Platform,
    capabilities: CapabilityChecker,
    damage: Mutex<DamageRegion>,
    scale_factor: Mutex<f32>,
    event_queue: Arc<EventQueue>,
    id: WindowId,
    #[cfg(feature = "wgpu")]
    surface_handle: Arc<NativeWindowHandle>,
    window_type: WindowType,
    close_flags: Arc<CloseFlags>,
}

impl Window {
    /// Creates a normal window, `width` by `height` logical pixels, titled `title`. The first
    /// window made sets the UI thread.
    ///
    /// # Errors
    ///
    /// [`AureaError::InvalidTitle`] for a title with a NUL byte,
    /// [`AureaError::WindowCreationFailed`] when the platform refuses, and
    /// [`AureaError::AbiVersionMismatch`] when the native library is not this crate's.
    pub fn new(title: &str, width: i32, height: i32) -> AureaResult<Self> {
        Self::with_type(title, width, height, WindowType::Normal)
    }

    /// Creates a window of `window_type`. Otherwise the same as [`Self::new`].
    pub fn with_type(
        title: &str,
        width: i32,
        height: i32,
        window_type: WindowType,
    ) -> AureaResult<Self> {
        Self::create(title, width, height, window_type, None)
    }

    /// A sheet over `parent`, shown centred on it. It stays above the parent, has no taskbar
    /// entry, and while it is shown the parent takes no input; closing the sheet gives the parent
    /// its input back and brings it forward.
    ///
    /// On macOS it is a document-modal sheet that slides from the parent's title bar. Windows,
    /// macOS and Linux only; other platforms return [`AureaError::Unsupported`].
    pub fn sheet(parent: &Self, title: &str, width: i32, height: i32) -> AureaResult<Self> {
        Self::create(title, width, height, WindowType::Sheet, Some(parent))
    }

    fn create(
        title: &str,
        width: i32,
        height: i32,
        window_type: WindowType,
        parent: Option<&Self>,
    ) -> AureaResult<Self> {
        const AUREA_FFI_ABI_VERSION: i32 = 2;

        static ABI_CHECK: OnceLock<Result<(), AureaError>> = OnceLock::new();

        ABI_CHECK
            .get_or_init(|| {
                let got = unsafe { ng_platform_get_abi_version() };
                if got != AUREA_FFI_ABI_VERSION {
                    return Err(AureaError::AbiVersionMismatch {
                        expected: AUREA_FFI_ABI_VERSION,
                        got,
                    });
                }
                Ok(())
            })
            .clone()?;

        acquire_platform()?;
        let mut guard = WindowBuildGuard::new();

        let platform = Platform::current();
        let capabilities = CapabilityChecker::new();

        info!("Creating window: {}x{}", width, height);

        if window_type == WindowType::Sheet
            && !matches!(
                platform,
                Platform::Desktop(
                    DesktopPlatform::MacOS | DesktopPlatform::Windows | DesktopPlatform::Linux
                )
            )
        {
            return Err(AureaError::Unsupported {
                operation: "create a sheet window",
                platform,
            });
        }
        if parent.is_some()
            && !matches!(
                platform,
                Platform::Desktop(
                    DesktopPlatform::MacOS | DesktopPlatform::Windows | DesktopPlatform::Linux
                )
            )
        {
            return Err(AureaError::Unsupported {
                operation: "attach a sheet to a parent window",
                platform,
            });
        }

        let title = c_title(title)?;
        let window_type_int = match window_type {
            WindowType::Normal => 0,
            WindowType::Popup => 1,
            WindowType::Tool => 2,
            WindowType::Utility => 3,
            WindowType::Sheet => 4,
            WindowType::Dialog => 5,
        };
        let handle = match parent {
            Some(parent) => native_sheet(parent.handle, &title, width, height),
            None => unsafe {
                ng_platform_create_window_with_type(title.as_ptr(), width, height, window_type_int)
            },
        };

        if handle.is_null() {
            return Err(AureaError::WindowCreationFailed);
        }
        let id = guard.own(handle);

        let scale_factor = unsafe { ng_platform_get_scale_factor(handle) };
        let event_queue = Arc::new(EventQueue::new());

        register_event_queue(handle, &event_queue);
        scale_factor_changed(handle, scale_factor);
        register_update_callbacks(handle);
        watch_window(handle);

        let close_flags = CloseFlags::shared();
        register_lifecycle_callback(
            handle,
            lifecycle::listener(handle, Arc::clone(&event_queue), Arc::clone(&close_flags)),
        );

        unsafe {
            ng_platform_window_set_lifecycle_callback(handle);
            ng_platform_window_set_scale_factor_callback(handle, ng_invoke_scale_factor_changed);
        }

        #[cfg(feature = "wgpu")]
        let surface_handle = Arc::new(
            native_handle_from_window_ptr(handle).ok_or(AureaError::WindowCreationFailed)?,
        );

        guard.disarm();
        Ok(Self {
            handle,
            id,
            #[cfg(feature = "wgpu")]
            surface_handle,
            menu_bar: None,
            content: None,
            platform,
            capabilities,
            damage: Mutex::new(DamageRegion::new(16)),
            scale_factor: Mutex::new(scale_factor),
            event_queue,
            close_flags,
            window_type,
        })
    }

    /// Moves the window to `x` and `y`, in the units [`WindowPlacement`] uses.
    pub fn set_position(&self, x: i32, y: i32) {
        ui_thread::check("Window::set_position");
        unsafe {
            ng_platform_window_set_position(self.handle, x, y);
        }
    }

    /// Where the window is, in the units [`Self::set_position`] takes.
    pub fn position(&self) -> (i32, i32) {
        native::position(self.handle)
    }

    /// Builds this window's menu bar and hands back a borrow of it, to add menus to. Errors where
    /// the platform has no window menu bar, or the `menu` feature is off. See [`crate::menu`].
    pub fn create_menu_bar(&mut self) -> AureaResult<&mut MenuBar> {
        let bar = menu::create_bar(self.handle, self.capabilities.has(Capability::MenuBar))?;
        Ok(self.menu_bar.insert(bar))
    }

    /// The platform this window runs on.
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// What this window's platform can do.
    pub fn capabilities(&self) -> &CapabilityChecker {
        &self.capabilities
    }

    /// The type the window was made with.
    pub fn window_type(&self) -> WindowType {
        self.window_type
    }

    /// The window's id. It stays the same for the window's life.
    pub fn id(&self) -> WindowId {
        self.id
    }

    /// A `Send + Sync` handle for reaching this window from another thread.
    pub fn proxy(&self) -> WindowProxy {
        WindowProxy::new(self.id)
    }

    pub(super) fn proxy_id(&self) -> WindowId {
        self.id
    }

    /// Runs the platform event loop until it stops, with this window's events and frames handled
    /// on the way. Call it on the UI thread, once the window is set up and shown.
    ///
    /// # Errors
    ///
    /// [`AureaError::EventLoopError`] if the platform loop fails.
    ///
    /// ```rust,no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", 800, 600)?;
    /// window.show();
    /// window.run()
    /// # }
    /// ```
    pub fn run(&self) -> AureaResult<()> {
        ui_thread::check("Window::run");
        let result = unsafe { ng_platform_run() };
        if result != 0 {
            return Err(AureaError::EventLoopError);
        }
        Ok(())
    }

    /// Runs `callback` with this window's id when its updates are processed. See
    /// [`Self::process_frames`].
    pub fn on_update<F>(&self, callback: F)
    where
        F: Fn(WindowId) + Send + Sync + 'static,
    {
        register_update_callback(self.handle, callback);
    }

    /// Sets the window's content, replacing whatever was there, which is then released.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the element has no native handle or the
    /// platform refuses it. The window keeps its old content then.
    pub fn set_content<E>(&mut self, element: E) -> AureaResult<()>
    where
        E: Element + 'static,
    {
        ui_thread::check("Window::set_content");
        let content_handle = element.handle();
        if content_handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        let result = unsafe { ng_platform_set_window_content(self.handle, content_handle) };
        native::plain_status(result)?;

        element.released_to_parent();

        if let Some(previous) = self.content.replace(Box::new(element)) {
            retire_content(previous, content_handle);
        }
        Ok(())
    }

    /// Schedules a frame to be drawn.
    pub fn schedule_frame(&self) {
        FrameScheduler::schedule();
    }

    /// Adds `rect` to the damage that needs redrawing, and schedules a frame.
    pub fn add_damage(&self, rect: Rect) {
        let mut damage = self.damage.lock().unwrap_or_else(PoisonError::into_inner);
        damage.add(rect);
        self.schedule_frame();
    }

    /// Takes the accumulated damage, if any.
    pub fn take_damage(&self) -> Option<Rect> {
        let mut damage = self.damage.lock().unwrap_or_else(PoisonError::into_inner);
        damage.take()
    }

    /// The scale factor last reported for this window: physical pixels per logical pixel. Updated
    /// by [`WindowEvent::ScaleFactorChanged`] and [`Self::update_scale_factor`].
    pub fn scale_factor(&self) -> f32 {
        *self
            .scale_factor
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the scale factor from the native window and stores it for [`Self::scale_factor`].
    pub fn update_scale_factor(&self) {
        let new_scale = unsafe { ng_platform_get_scale_factor(self.handle) };
        *self
            .scale_factor
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = new_scale;
    }

    /// Registers a callback for window lifecycle events.
    pub fn on_lifecycle_event<F>(&self, callback: F)
    where
        F: Fn(LifecycleEvent) + Send + Sync + 'static,
    {
        let window_handle = self.handle;
        subscribe_lifecycle_callback(window_handle, Arc::new(callback));

        unsafe {
            ng_platform_window_set_lifecycle_callback(window_handle);
        }
    }

    /// The native window handle, for an external renderer.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    /// let native_handle = window.native_handle();
    /// // Use native_handle with external rendering APIs
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "wgpu")]
    pub fn native_handle(&self) -> Option<NativeWindowHandle> {
        use crate::integration::wgpu::WindowNativeHandle;
        WindowNativeHandle::native_handle_impl(self)
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn surface_target(&self) -> &NativeWindowHandle {
        &self.surface_handle
    }

    /// Poll window events (non-blocking).
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut window = Window::new("App", 800, 600)?;
    ///
    /// // Register callbacks
    /// window.on_event(|event| {
    ///     match event {
    ///         aurea::WindowEvent::CloseRequested => {
    ///             println!("Window close requested");
    ///         }
    ///         _ => {}
    ///     }
    /// });
    ///
    /// // In your event loop:
    /// loop {
    ///     let events = window.poll_events(); // Callbacks are called automatically
    ///     // You can also manually process events if needed
    ///     for event in events {
    ///         match event {
    ///             aurea::WindowEvent::CloseRequested => break,
    ///             _ => {}
    ///         }
    ///     }
    ///     window.process_frames()?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn poll_events(&self) -> Vec<WindowEvent> {
        ui_thread::check("Window::poll_events");
        pump_platform_events();
        self.drain_events()
    }

    /// Delivers new consecutive pen samples as `WindowEvent::PenBatch`, at most
    /// 64 samples per event. Input ordering and sample timestamps are preserved.
    /// Disabled by default; applies to the desktop event queue on every platform.
    pub fn set_pen_batching(&self, enabled: bool) {
        ui_thread::check("Window::set_pen_batching");
        pen::set_batching(&self.event_queue, enabled);
    }

    /// Groups consecutive native pen readings into events of up to `size`
    /// samples (maximum 256). Zero restores individual `Pen` events. A batch is
    /// delivered on the next event drain even when not full; this adds no timer
    /// or sample-rate limit. Applies to the desktop queue on every platform.
    /// Use [`PenSampler`] for per-tool rate limits and stabilization while keeping
    /// the original events available to other consumers.
    ///
    /// ```rust,no_run
    /// use aurea::{PenSampler, PenSampling, Window, WindowEvent};
    /// use std::time::Duration;
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Brush input", 800, 600)?;
    /// window.set_pen_batch_size(64);
    /// let mut brush = PenSampler::new(PenSampling {
    ///     position_smoothing: Duration::from_millis(20),
    ///     pressure_smoothing: Duration::from_millis(8),
    ///     reset_after: Duration::from_millis(250),
    ///     ..PenSampling::at_hz(240)
    /// });
    /// for event in window.poll_events() {
    ///     if matches!(event, WindowEvent::Unfocused) {
    ///         brush.reset();
    ///     }
    ///     for raw in event.pen_samples() {
    ///         if let Some(sample) = brush.sample(*raw) {
    ///             // Send `sample` to the brush; retain `raw` for stroke recording.
    ///             # let _ = sample;
    ///         }
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_pen_batch_size(&self, size: usize) {
        ui_thread::check("Window::set_pen_batch_size");
        pen::set_batch_size(&self.event_queue, size);
    }

    /// Which source the latest pen sample came from, so an app can show it; see
    /// [`crate::set_pen_mode`] to choose one.
    pub fn pen_source(&self) -> PenSource {
        pen_source()
    }

    /// Current pen batch limit, or zero for individual pen events.
    pub fn pen_batch_size(&self) -> usize {
        ui_thread::check("Window::pen_batch_size");
        pen::batch_size(&self.event_queue)
    }

    /// Waits until something happens, then hands back this window's events, for an app that runs
    /// its own loop instead of [`Self::run`]. A [`WindowProxy`] from another thread ends the wait.
    /// `timeout` of `None` waits without a limit. A timeout too long for the platform is capped.
    ///
    /// ```rust,no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", 800, 600)?;
    /// window.show();
    /// loop {
    ///     for event in window.wait_events(None) {
    ///         if matches!(event, aurea::WindowEvent::CloseRequested) {
    ///             return Ok(());
    ///         }
    ///     }
    /// }
    /// # }
    /// ```
    pub fn wait_events(&self, timeout: Option<Duration>) -> Vec<WindowEvent> {
        ui_thread::check("Window::wait_events");
        let timeout_ms =
            timeout.map_or(-1, |t| c_int::try_from(t.as_millis()).unwrap_or(c_int::MAX));
        pump_for_reader(|| unsafe {
            ng_platform_wait_events(timeout_ms);
        });
        self.drain_events()
    }

    /// Runs calls posted to this window and queued UI-thread work.
    fn drain_shared(&self) {
        proxy::drain_for(self);
        dispatch::drain();
    }

    pub(super) fn drain_events(&self) -> Vec<WindowEvent> {
        self.drain_shared();

        let mut events = take_unread(self.handle);
        let queued = self.event_queue.pop_all();
        for event in events.iter().chain(&queued) {
            if let WindowEvent::ScaleFactorChanged { scale_factor } = event {
                *self
                    .scale_factor
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = *scale_factor;
            }
        }
        dispatch_window_events(self.handle, &queued);
        events.extend(queued);
        events
    }

    /// Runs the work queued for this window: calls from its [`WindowProxy`], UI-thread tasks, the
    /// update callbacks from [`Self::on_update`], then the scheduled frame, which advances the
    /// frame clock, the tickers and the canvas redraws. Call it on the UI thread. Canvas redraw
    /// errors are logged, not returned.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut window = Window::new("App", 800, 600)?;
    ///
    /// // In your event loop:
    /// loop {
    ///     let events = window.poll_events();
    ///     // Process events...
    ///     window.process_frames()?; // Process scheduled canvas redraws
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn process_frames(&self) -> AureaResult<()> {
        ui_thread::check("Window::process_frames");
        self.drain_shared();
        process_window_updates(self.handle);
        FrameScheduler::process_frames()
    }

    /// Adds a listener; every listener runs for each event, in the order added.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    ///
    /// window.on_event(|event| {
    ///     match event {
    ///         aurea::WindowEvent::CloseRequested => {
    ///             println!("Window close requested");
    ///         }
    ///         aurea::WindowEvent::Resized { width, height, .. } => {
    ///             println!("Window resized to {}x{}", width, height);
    ///         }
    ///         _ => {}
    ///     }
    /// });
    ///
    /// // Call poll_events() in your event loop to trigger callbacks
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_event<F>(&self, callback: F)
    where
        F: Fn(&WindowEvent) + 'static,
    {
        ui_thread::check("Window::on_event");
        register_event_callback(self.handle, Rc::new(callback));
    }

    /// Asks the window to close, as its close button does. An answer from
    /// [`Self::on_close_request`] still applies. To close past a guard, use [`Self::close`].
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    /// window.request_close();
    /// # Ok(())
    /// # }
    /// ```
    pub fn request_close(&self) {
        unsafe {
            ng_platform_window_request_close(self.handle);
        }
    }

    /// Sets the window title.
    ///
    /// # Errors
    ///
    /// [`AureaError::InvalidTitle`] when the title has a NUL byte.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    /// window.set_title("New Title");
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_title(&self, title: &str) -> AureaResult<()> {
        ui_thread::check("Window::set_title");
        let title_cstr = c_title(title)?;
        unsafe {
            ng_platform_window_set_title(self.handle, title_cstr.as_ptr());
        }
        Ok(())
    }

    /// Sets the window icon from PNG bytes. The image is decoded to RGBA and passed to
    /// [`Self::set_icon_rgba`]. The input and the decoded pixels are each limited to 64 MiB.
    ///
    /// # Errors
    ///
    /// The decode error when `png` is not a PNG, or [`AureaError::ElementOperationFailed`] from
    /// [`Self::set_icon_rgba`].
    pub fn set_icon_png(&self, png: &[u8]) -> AureaResult<()> {
        const MAX_BYTES: usize = 64 * 1024 * 1024;
        let icon = ClipboardImage::from_png(png, MAX_BYTES)?;
        self.set_icon_rgba(&icon.rgba, icon.width, icon.height)
    }

    /// Sets the window icon from tightly packed RGBA8 pixels, `width` by `height`, four bytes a
    /// pixel. Each side must be non-zero and at most `i32::MAX`.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the sizes do not fit `rgba`, or the platform
    /// refuses the icon.
    pub fn set_icon_rgba(&self, rgba: &[u8], width: u32, height: u32) -> AureaResult<()> {
        ui_thread::check("Window::set_icon_rgba");
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(AureaError::ElementOperationFailed)?;
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || rgba.len() != expected
        {
            return Err(AureaError::ElementOperationFailed);
        }
        let result =
            unsafe { ng_platform_window_set_icon_rgba(self.handle, rgba.as_ptr(), width, height) };
        native::plain_status(result)
    }

    /// Sets the window's icon from `set`: on Windows a size chosen for the title bar and one for
    /// Alt+Tab at the window's scale, each with its own pixels. Elsewhere the largest, which the
    /// system scales itself. Set it again after moving to a screen of another scale.
    pub fn set_icon_set(&self, set: &ImageSet) -> AureaResult<()> {
        let Some(largest) = set.images().last() else {
            return Err(AureaError::ElementOperationFailed);
        };
        #[cfg(windows)]
        {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetSystemMetricsForDpi(metric: i32, dpi: u32) -> i32;
            }
            const SM_CXICON: i32 = 11;
            const SM_CXSMICON: i32 = 49;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let dpi = (self.scale_factor() * 96.0).round() as u32;
            let size = |metric| {
                let pixels = unsafe { GetSystemMetricsForDpi(metric, dpi) };
                u32::try_from(pixels).unwrap_or(16)
            };
            let big = set.nearest(size(SM_CXICON)).unwrap_or(largest);
            self.set_icon_rgba(&big.data, big.width, big.height)?;
            let small = set.nearest(size(SM_CXSMICON)).unwrap_or(largest);
            unsafe extern "C" {
                fn ng_windows_window_set_small_icon_rgba(
                    window: *mut c_void,
                    rgba: *const u8,
                    width: u32,
                    height: u32,
                ) -> c_int;
            }
            let result = unsafe {
                ng_windows_window_set_small_icon_rgba(
                    self.handle,
                    small.data.as_ptr(),
                    small.width,
                    small.height,
                )
            };
            if result == 0 {
                Ok(())
            } else {
                Err(AureaError::ElementOperationFailed)
            }
        }
        #[cfg(not(windows))]
        self.set_icon_rgba(&largest.data, largest.width, largest.height)
    }

    /// Sets the content size in logical pixels (points on macOS). Does nothing on iOS and Android,
    /// which fill the screen.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    /// window.set_size(1024, 768);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_size(&self, width: u32, height: u32) {
        ui_thread::check("Window::set_size");
        unsafe {
            ng_platform_window_set_size(
                self.handle,
                native::to_native_dim(width),
                native::to_native_dim(height),
            );
        }
    }

    /// Sets the smallest content size, in logical pixels, the user can resize the window to; 0
    /// leaves that axis free. A window already smaller grows to it. Unsupported on iOS and Android.
    pub fn set_min_size(&self, width: u32, height: u32) -> AureaResult<()> {
        ui_thread::check("Window::set_min_size");
        let (Ok(width), Ok(height)) = (i32::try_from(width), i32::try_from(height)) else {
            return Err(AureaError::ElementOperationFailed);
        };
        let code = unsafe { ng_platform_window_set_min_size(self.handle, width, height) };
        status("Window::set_min_size", code)
    }

    /// The content size, in logical pixels (points on macOS and iOS). On Android it is the display
    /// size in physical pixels.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    /// let (width, height) = window.size();
    /// println!("Window size: {}x{}", width, height);
    /// # Ok(())
    /// # }
    /// ```
    pub fn size(&self) -> (u32, u32) {
        let (width, height) = native::size(self.handle);
        (width.cast_unsigned(), height.cast_unsigned())
    }

    /// The size the canvas draws at, in physical pixels: [`Self::size`] times the screen's
    /// scale, rounded the way [`WindowEvent::Resized`] reports it. What a GPU surface should be.
    pub fn canvas_size(&self) -> (u32, u32) {
        let (width, height) = self.size();
        let scale = native::scale(self.handle);
        (
            native::canvas_pixels(width, scale),
            native::canvas_pixels(height, scale),
        )
    }

    /// Whether the window has the keyboard focus.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", 800, 600)?;
    /// if window.is_focused() {
    ///     println!("Window is focused");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_focused(&self) -> bool {
        unsafe { ng_platform_window_is_focused(self.handle) != 0 }
    }

    /// How much of this window shows: other windows over it, minimized, off screen or on another
    /// virtual desktop. Windows measures the covered part; macOS tells only visible or covered,
    /// and Linux only shown or minimized. [`WindowEvent::OcclusionChanged`] says when it changes.
    pub fn occlusion(&self) -> Occlusion {
        Occlusion::from_raw(unsafe { ng_platform_window_occlusion(self.handle) })
    }

    /// The refresh rate of the screen the window is on, in hertz, such as 60, 120 or 144; `None`
    /// when the system does not say.
    pub fn refresh_rate(&self) -> Option<f32> {
        let millihertz = unsafe { ng_platform_window_refresh_rate(self.handle) };
        (millihertz > 0).then(|| millihertz as f32 / 1000.0)
    }

    /// Asks the user to look at the window while it is in the background: Windows flashes its
    /// taskbar entry, macOS bounces the dock icon, Linux marks it urgent until it comes to the
    /// front. `critical` keeps flashing or bouncing until then too. Nothing happens while the
    /// window is in front.
    pub fn request_attention(&self, critical: bool) -> AureaResult<()> {
        ui_thread::check("Window::request_attention");
        let result =
            unsafe { ng_platform_window_request_attention(self.handle, i32::from(critical)) };
        status("Window::request_attention", result)
    }

    /// Where the window sits, for [`Window::set_placement`] on the next start. A maximized or
    /// full screen window gives the rect it had before, on every platform.
    pub fn placement(&self) -> AureaResult<WindowPlacement> {
        const MAXIMIZED: c_int = 1;
        const MINIMIZED: c_int = 2;
        let mut rect = [0; 4];
        let state = unsafe { ng_platform_window_get_placement(self.handle, rect.as_mut_ptr()) };
        status("Window::placement", state)?;
        let [x, y, width, height] = rect;
        Ok(WindowPlacement {
            x,
            y,
            width,
            height,
            maximized: state & MAXIMIZED != 0,
            minimized: state & MINIMIZED != 0,
        })
    }

    /// Puts the window where `placement` says, moved onto a screen if that one is gone, and
    /// maximizes it when it was. A hidden window stays hidden until [`Window::show`].
    pub fn set_placement(&self, placement: &WindowPlacement) -> AureaResult<()> {
        ui_thread::check("Window::set_placement");
        let rect = [placement.x, placement.y, placement.width, placement.height];
        let maximized = i32::from(placement.maximized);
        let result =
            unsafe { ng_platform_window_set_placement(self.handle, rect.as_ptr(), maximized) };
        status("Window::set_placement", result)
    }

    /// Shows or hides the cursor over this window.
    pub fn set_cursor_visible(&self, visible: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor_visible");
        let result =
            unsafe { ng_platform_window_set_cursor_visible(self.handle, i32::from(visible)) };
        native::plain_status(result)
    }

    /// Sets the cursor shown over this window's content, until changed.
    pub fn set_cursor(&self, icon: CursorIcon) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor");
        let result = unsafe { ng_platform_window_set_cursor_icon(self.handle, icon as i32) };
        native::plain_status(result)
    }

    /// Sets an RGBA8 cursor with a hotspot in image pixels. The hotspot must lie inside the image.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] for an empty image, a hotspot outside it, or pixel
    /// data that is not `width * height * 4` bytes.
    pub fn set_cursor_image(&self, image: &Image, hotspot: (u32, u32)) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor_image");
        if image.width == 0
            || image.height == 0
            || hotspot.0 >= image.width
            || hotspot.1 >= image.height
            || (image.width as usize)
                .checked_mul(image.height as usize)
                .and_then(|n| n.checked_mul(4))
                != Some(image.data.len())
        {
            return Err(AureaError::ElementOperationFailed);
        }
        let result = unsafe {
            ng_platform_window_set_cursor_rgba(
                self.handle,
                image.data.as_ptr(),
                image.width,
                image.height,
                hotspot.0,
                hotspot.1,
            )
        };
        native::plain_status(result)
    }

    /// Tells the input method where the text caret is, in logical pixels relative to the content,
    /// so its candidate window opens beside the text instead of in a corner.
    pub fn set_ime_cursor_area(&self, area: Rect) -> AureaResult<()> {
        ui_thread::check("Window::set_ime_cursor_area");
        ime::set_cursor_area(self.handle, area)
    }

    /// Lets an input method compose in this window, or keeps it out so keys type as they are:
    /// off where no text field has focus, so a shortcut key is not taken into a composition, and
    /// for a password. On by default; systems without the switch keep it on.
    pub fn set_ime_allowed(&self, allowed: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_ime_allowed");
        ime::set_allowed(self.handle, allowed)
    }

    /// Keys this window keeps for itself even while a child view, such as an embedded web view, has
    /// keyboard focus.
    pub fn set_shortcuts(&self, shortcuts: &[(KeyCode, Modifiers)]) -> AureaResult<()> {
        ui_thread::check("Window::set_shortcuts");
        let (keycodes, modifiers): (Vec<u32>, Vec<u32>) = shortcuts
            .iter()
            .filter_map(|(key, mods)| Some((key.to_raw()?, mods.bits())))
            .unzip();
        let count =
            i32::try_from(keycodes.len()).map_err(|_| AureaError::ElementOperationFailed)?;
        let result = unsafe {
            ng_platform_window_set_shortcuts(
                self.handle,
                keycodes.as_ptr(),
                modifiers.as_ptr(),
                count,
            )
        };
        native::plain_status(result)
    }

    /// Set cursor grab mode for this window. `Locked` needs the `raw-mouse` feature; without it,
    /// it returns [`AureaError::Unsupported`] and leaves the cursor as it is.
    pub fn set_cursor_grab(&self, mode: CursorGrabMode) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor_grab");
        if mode == CursorGrabMode::Locked && !raw::built() {
            return Err(AureaError::unsupported(
                "cursor lock without the raw-mouse feature",
            ));
        }
        let result = unsafe { ng_platform_window_set_cursor_grab(self.handle, mode as i32) };
        native::plain_status(result)
    }

    /// The platform's window object: an `HWND` on Windows, an `NSWindow` on macOS, a `GtkWindow`
    /// on Linux. The window owns it, so the caller must not destroy it, and it is only valid while
    /// this window lives.
    pub fn handle(&self) -> *mut c_void {
        self.handle
    }

    /// Shows the window, if it is hidden.
    pub fn show(&self) {
        ui_thread::check("Window::show");
        unsafe {
            ng_platform_window_show(self.handle);
        }
    }

    /// Brings the window forward and gives it the keyboard, restoring it if minimized, such as for
    /// [`WindowEvent::OpenRequested`]. Windows may only flash it if the user is in another app.
    pub fn focus(&self) {
        ui_thread::check("Window::focus");
        unsafe {
            ng_platform_window_focus(self.handle);
        }
    }

    /// Hides the window. It is not destroyed, and [`Self::show`] brings it back.
    pub fn hide(&self) {
        ui_thread::check("Window::hide");
        unsafe {
            ng_platform_window_hide(self.handle);
        }
    }

    /// Makes closing the window hide it instead of destroying it. Windows, macOS and Linux only;
    /// elsewhere this returns [`AureaError::Unsupported`].
    pub fn set_hide_on_close(&self, hide: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_hide_on_close");
        if !cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            return Err(AureaError::Unsupported {
                operation: "hide a window on close",
                platform: Platform::current(),
            });
        }
        let result = unsafe { ng_platform_window_set_hide_on_close(self.handle, i32::from(hide)) };
        if result != 0 {
            return Err(AureaError::PlatformError(result));
        }
        Ok(())
    }

    /// Keeps the window open when the person asks it to close, until [`Self::close`] or an answer
    /// from [`Self::on_close_request`].
    pub fn set_close_guard(&self, guarded: bool) {
        ui_thread::check("Window::set_close_guard");
        native::set_close_guard(self.handle, guarded);
    }

    /// Asks `answer` when the person closes the window: a [`CloseAnswer`], or true to close it and
    /// false to keep it. With [`CloseAnswer::Wait`], for a question or a save still running, it is
    /// not asked again until [`Self::answer_close`], which a worker reaches through a
    /// [`WindowProxy`].
    ///
    /// ```no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// use aurea::{CloseAnswer, Window};
    /// let window = Window::new("Editor", 800, 600)?;
    /// window.on_close_request(|| {
    ///     // start the save here; when it is done, call answer_close(saved)
    ///     CloseAnswer::Wait
    /// });
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_close_request<A: Into<CloseAnswer>>(&self, answer: impl Fn() -> A + 'static) {
        self.set_close_guard(true);
        let handle = self.handle;
        let flags = Arc::clone(&self.close_flags);
        self.on_event(move |event| {
            if !matches!(event, WindowEvent::CloseRequested) || flags.is_waiting() {
                return;
            }
            match answer().into() {
                CloseAnswer::Close => native::force_close(handle, &flags),
                CloseAnswer::Keep => {}
                CloseAnswer::Wait => flags.set_waiting(true),
            }
        });
    }

    /// Ends a [`CloseAnswer::Wait`]: true closes the window, and false keeps it open, as for a save
    /// that failed, and the next close asks again.
    pub fn answer_close(&self, close: bool) {
        ui_thread::check("Window::answer_close");
        self.close_flags.set_waiting(false);
        if close {
            self.close();
        }
    }

    /// Closes the window, even while it is guarded.
    pub fn close(&self) {
        ui_thread::check("Window::close");
        native::force_close(self.handle, &self.close_flags);
    }

    /// Whether the window is shown, as opposed to hidden with [`Self::hide`].
    pub fn is_visible(&self) -> bool {
        unsafe { ng_platform_window_is_visible(self.handle) != 0 }
    }
}

/// What [`Window::on_close_request`] does when the person closes the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloseAnswer {
    /// Close it now.
    Close,
    /// Keep it open.
    Keep,
    /// Keep it open and ask nothing more until [`Window::answer_close`].
    Wait,
}

impl From<bool> for CloseAnswer {
    fn from(close: bool) -> Self {
        if close { Self::Close } else { Self::Keep }
    }
}

pub(super) fn pump_platform_events() {
    pump_for_reader(|| unsafe {
        ng_platform_poll_events();
    });
}

/// Undoes a half-built window when `create` returns early. Holds the platform reference
/// from `acquire_platform` until the native window is owned, then tears that down instead.
struct WindowBuildGuard {
    native: Option<(*mut c_void, WindowId)>,
    armed: bool,
}

impl WindowBuildGuard {
    fn new() -> Self {
        Self {
            native: None,
            armed: true,
        }
    }

    /// Claims the new native window, so any later early return tears it down.
    fn own(&mut self, handle: *mut c_void) -> WindowId {
        let id = WindowId::claim(handle);
        proxy::register(id);
        native::set_owner(handle, id);
        self.native = Some((handle, id));
        id
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for WindowBuildGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        match self.native {
            Some((handle, id)) => teardown_window(handle, id),
            None => release_platform(),
        }
    }
}

/// The native sheet over `parent`. `create` refuses a parent on the other platforms, so the
/// symbol is only linked where it exists.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn native_sheet(parent: *mut c_void, title: &CString, width: i32, height: i32) -> *mut c_void {
    unsafe { ng_platform_create_sheet(parent, title.as_ptr(), width, height) }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn native_sheet(_parent: *mut c_void, _title: &CString, _width: i32, _height: i32) -> *mut c_void {
    null_mut()
}

/// Forgets what Aurea keeps under a window's handle value. The platform calls this when it
/// destroys the window, so a window that later gets the same value starts clean.
pub(crate) fn forget_handle(handle: *mut c_void) {
    unregister_lifecycle_callback(handle);
    unregister_event_queue(handle);
    unregister_update_callbacks(handle);
    unregister_event_callbacks(handle);
    forget_window(handle);
    WindowId::forget(handle);
}

fn teardown_window(handle: *mut c_void, id: WindowId) {
    proxy::clear_for(id);

    // a window the platform closed may have had its handle value given to another window
    if native::still_ours(handle, id) {
        forget_handle(handle);
        unsafe {
            ng_platform_destroy_window(handle);
        }
    }

    release_platform();
}

/// Frees the content that `set_content` replaced. The platform detaches it first. It is freed
/// only if the detach works or the platform has no detach; otherwise it is left alive, since the
/// native side still holds it.
fn retire_content(previous: Box<dyn Element>, current: *mut c_void) {
    let stale = previous.handle();
    drop(previous);
    if stale.is_null() || stale == current {
        return;
    }
    let detached = unsafe { ng_platform_detach_element(stale) };
    if detached == NG_SUCCESS || detached == NG_ERROR_UNSUPPORTED {
        unsafe { ng_platform_destroy_element(stale) };
    } else {
        error!(
            "could not reclaim the previous window content (error {detached}); leaving it rather than freeing something this window no longer owns"
        );
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        teardown_window(self.handle, self.id);
    }
}

#[cfg(test)]
mod event_queue_tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn event_queue_push_pop_all() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::CloseRequested);
        queue.push(WindowEvent::Focused);
        let out = queue.pop_all();
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], WindowEvent::CloseRequested));
        assert!(matches!(out[1], WindowEvent::Focused));
        assert!(queue.pop_all().is_empty());
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_waiting_close_is_not_asked_again_until_it_is_answered() -> AureaResult<()> {
        let window = Window::new("test", 200, 100)?;
        let asked = Rc::new(RefCell::new(0));
        let count = Rc::clone(&asked);
        window.on_close_request(move || {
            *count.borrow_mut() += 1;
            CloseAnswer::Wait
        });
        let close = [WindowEvent::CloseRequested];
        dispatch_window_events(window.handle, &close);
        dispatch_window_events(window.handle, &close);
        assert_eq!(*asked.borrow(), 1);
        // a refused save: still open, and the next close asks again.
        window.answer_close(false);
        dispatch_window_events(window.handle, &close);
        assert_eq!(*asked.borrow(), 2);
        assert!(!window.close_flags.is_forced());
        Ok(())
    }

    #[test]
    fn forced_close_is_swallowed_once() {
        let flags = CloseFlags::default();
        flags.mark_forced();
        assert!(flags.take_forced());
        assert!(!flags.take_forced());
    }

    #[test]
    fn dispatch_invokes_registered_callbacks() {
        let handle = 0xBEEF as *mut c_void;
        let received = Rc::new(RefCell::new(Vec::new()));
        let rec = Rc::clone(&received);
        register_event_callback(
            handle,
            Rc::new(move |e: &WindowEvent| rec.borrow_mut().push(e.clone())),
        );

        dispatch_window_events(handle, &[WindowEvent::CloseRequested, WindowEvent::Focused]);

        assert_eq!(received.borrow().len(), 2);
        unregister_event_callbacks(handle);
    }

    #[test]
    fn dispatch_after_unregister_is_a_noop() {
        let handle = 0xF00D as *mut c_void;
        let seen = Rc::new(RefCell::new(0));
        let seen_clone = Rc::clone(&seen);
        register_event_callback(
            handle,
            Rc::new(move |_: &WindowEvent| *seen_clone.borrow_mut() += 1),
        );
        unregister_event_callbacks(handle);

        dispatch_window_events(handle, &[WindowEvent::Focused]);

        assert_eq!(*seen.borrow(), 0);
    }

    #[test]
    fn modifiers_from_bits_and_is_any() {
        let none = Modifiers::from_bits(0);
        assert!(!none.is_any());
        assert!(!none.shift && !none.ctrl && !none.alt && !none.meta);

        let shift = Modifiers::from_bits(0b0001);
        assert!(shift.is_any());
        assert!(shift.shift && !shift.ctrl);

        let all = Modifiers::from_bits(0b1111);
        assert!(all.is_any());
        assert!(all.shift && all.ctrl && all.alt && all.meta);
    }

    #[test]
    fn modifiers_default() {
        let m = Modifiers::default();
        assert!(!m.is_any());
    }

    #[test]
    fn event_queue_key_input() {
        let queue = EventQueue::new();
        let mods = Modifiers::from_bits(0b0010);
        queue.push(WindowEvent::KeyInput {
            key: KeyCode::A,
            pressed: true,
            modifiers: mods,
        });
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        assert!(matches!(
            &out[0],
            WindowEvent::KeyInput {
                key: KeyCode::A,
                pressed: true,
                ..
            }
        ));
    }

    #[test]
    fn event_queue_mouse_button() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 10.0,
            y: 20.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        match &out[0] {
            WindowEvent::MouseButton {
                button,
                pressed,
                x,
                y,
                click_count,
                ..
            } => {
                assert_eq!(*button, MouseButton::Left);
                assert!(*pressed);
                assert_eq!((*x, *y), (10.0, 20.0));
                assert_eq!(*click_count, 1);
            }
            _ => unreachable!("just pushed a MouseButton event"),
        }
    }

    #[test]
    fn event_queue_scroll() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::Scroll(ScrollEvent::wheel(
            1.0,
            -2.0,
            1.0,
            Modifiers::default(),
        )));
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        match &out[0] {
            WindowEvent::Scroll(ScrollEvent {
                delta_x, delta_y, ..
            }) => {
                assert_eq!(*delta_x, 1.0);
                assert_eq!(*delta_y, -2.0);
            }
            _ => unreachable!("just pushed a Scroll event"),
        }
    }

    #[test]
    fn event_queue_text_input() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::TextInput {
            text: "hello".into(),
        });
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        match &out[0] {
            WindowEvent::TextInput { text } => assert_eq!(text, "hello"),
            _ => unreachable!("just pushed a TextInput event"),
        }
    }

    #[test]
    fn event_queue_focus() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::Focused);
        queue.push(WindowEvent::Unfocused);
        let out = queue.pop_all();
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], WindowEvent::Focused));
        assert!(matches!(out[1], WindowEvent::Unfocused));
    }

    #[test]
    fn event_queue_resized() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::Resized {
            width: 800,
            height: 600,
            scale: 2.0,
            canvas_width: 1600,
            canvas_height: 1200,
        });
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        assert!(matches!(
            &out[0],
            WindowEvent::Resized {
                width: 800,
                height: 600,
                scale: 2.0,
                canvas_width: 1600,
                canvas_height: 1200,
            }
        ));
    }

    #[test]
    fn event_queue_scale_factor_changed() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        match &out[0] {
            WindowEvent::ScaleFactorChanged { scale_factor } => assert_eq!(*scale_factor, 2.0),
            _ => unreachable!("just pushed a ScaleFactorChanged event"),
        }
    }
}

#[cfg(test)]
#[cfg(feature = "widgets")]
mod window_content_tests {
    use crate::{AureaResult, Window};

    #[test]
    #[ignore = "creates native elements; run with --ignored"]
    fn replacing_window_content_destroys_the_old_content() -> AureaResult<()> {
        use crate::elements::{Element, Label};

        let mut window = Window::new("replace", 300, 200)?;

        let first = Label::new("first")?;
        let first_handle = first.handle();
        window.set_content(first)?;

        let second = Label::new("second")?;
        let second_handle = second.handle();
        window.set_content(second)?;

        assert_ne!(first_handle, second_handle);
        window.set_title("replaced")?;
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod gtk_multi_window_tests {
    //! Closing one window must not take the whole application with it.

    use crate::{AureaResult, Window};
    use std::os::raw::{c_int, c_void};
    use std::ptr::null_mut;
    use std::sync::PoisonError;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    unsafe extern "C" {
        fn gtk_widget_destroy(widget: *mut c_void);
        fn gtk_main_level() -> c_uint;
        fn g_idle_add(function: extern "C" fn(*mut c_void) -> c_int, data: *mut c_void) -> c_uint;
        fn g_timeout_add(
            interval: c_uint,
            function: extern "C" fn(*mut c_void) -> c_int,
            data: *mut c_void,
        ) -> c_uint;
    }
    #[allow(non_camel_case_types)]
    type c_uint = u32;

    const REMOVE: c_int = 0;

    static LEVEL_AFTER_FIRST_CLOSE: AtomicI32 = AtomicI32::new(-1);
    static SECOND: AtomicI32 = AtomicI32::new(0);
    static SECOND_PTR: AtomicUsize = AtomicUsize::new(0);
    static FIRST_PTR: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn close_first(_: *mut c_void) -> c_int {
        unsafe { gtk_widget_destroy(FIRST_PTR.load(Ordering::SeqCst) as *mut c_void) };
        REMOVE
    }

    extern "C" fn observe_then_close_second(_: *mut c_void) -> c_int {
        LEVEL_AFTER_FIRST_CLOSE.store(unsafe { gtk_main_level() } as i32, Ordering::SeqCst);
        unsafe { gtk_widget_destroy(SECOND_PTR.load(Ordering::SeqCst) as *mut c_void) };
        REMOVE
    }

    extern "C" fn bail_out(_: *mut c_void) -> c_int {
        unsafe {
            if gtk_main_level() > 0 {
                gtk_main_quit();
            }
        }
        REMOVE
    }

    unsafe extern "C" {
        fn gtk_main_quit();
    }

    #[test]
    #[ignore = "runs a real GTK main loop; run with --ignored"]
    fn closing_one_window_leaves_the_others_running() -> AureaResult<()> {
        let first = Window::new("first", 200, 150)?;
        let second = Window::new("second", 200, 150)?;
        first.show();
        second.show();

        FIRST_PTR.store(first.handle() as usize, Ordering::SeqCst);
        SECOND_PTR.store(second.handle() as usize, Ordering::SeqCst);
        SECOND.store(1, Ordering::SeqCst);

        unsafe {
            g_idle_add(close_first, null_mut());
            g_timeout_add(150, observe_then_close_second, null_mut());
            g_timeout_add(3000, bail_out, null_mut());
        }

        first.run()?;

        drop(first);
        drop(second);
        assert_eq!(
            super::PLATFORM
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .windows,
            0
        );

        assert!(
            LEVEL_AFTER_FIRST_CLOSE.load(Ordering::SeqCst) > 0,
            "the loop ended when the first of two windows closed, so the second \
             window's application would have exited with it"
        );
        Ok(())
    }
}
#[cfg(all(test, target_os = "linux", feature = "widgets"))]
mod gtk_shortcuts_tests {
    //! Window shortcuts reach the window while a child widget has focus, on GTK, and typing still
    //! reaches a focused native entry.

    use crate::elements::{Container, Element, Orientation, Stack, TextField};
    use crate::{AureaResult, KeyCode, Modifiers, Window, WindowEvent};
    use std::ffi::CStr;
    use std::os::raw::{c_char, c_void};
    use std::thread::sleep;
    use std::time::Duration;

    const GDK_KEY_PRESS: i32 = 8;
    const GDK_KEY_F6: u32 = 0xffc3;
    const GDK_KEY_B: u32 = 0x062;

    #[repr(C)]
    struct GdkEventKey {
        kind: i32,
        window: *mut c_void,
        send_event: i8,
        time: u32,
        state: u32,
        keyval: u32,
        length: i32,
        string: *mut c_char,
        hardware_keycode: u16,
        group: u8,
        is_modifier: u32,
    }

    unsafe extern "C" {
        fn gtk_widget_get_window(widget: *mut c_void) -> *mut c_void;
        fn gtk_window_set_focus(window: *mut c_void, focus: *mut c_void);
        fn gtk_entry_get_text(entry: *mut c_void) -> *const c_char;
        fn gdk_event_new(kind: i32) -> *mut GdkEventKey;
        fn gdk_event_free(event: *mut GdkEventKey);
        fn gtk_main_do_event(event: *mut GdkEventKey);
        fn g_object_ref(object: *mut c_void) -> *mut c_void;
        fn gdk_keyval_to_unicode(keyval: u32) -> u32;
    }

    fn window_with_field() -> AureaResult<(Window, *mut c_void)> {
        let mut window = Window::new("shortcuts", 300, 200)?;
        let field = TextField::new()?;
        let entry = field.handle();
        let mut stack = Stack::new(Orientation::Vertical)?;
        stack.add(field)?;
        window.set_content(stack)?;
        window.show();
        for _ in 0..100 {
            let _ = window.poll_events();
            if !unsafe { gtk_widget_get_window(window.handle()) }.is_null() {
                break;
            }
            sleep(Duration::from_millis(5));
        }
        unsafe { gtk_window_set_focus(window.handle(), entry) };
        Ok((window, entry))
    }

    fn press(window: &Window, keyval: u32) {
        unsafe {
            let event = gdk_event_new(GDK_KEY_PRESS);
            let gdk_window = gtk_widget_get_window(window.handle());
            (*event).window = g_object_ref(gdk_window);
            (*event).send_event = 1;
            (*event).keyval = keyval;
            let text = char::from_u32(gdk_keyval_to_unicode(keyval)).filter(|c| !c.is_control());
            (*event).length = i32::from(text.is_some());
            gtk_main_do_event(event);
            gdk_event_free(event);
        }
    }

    fn pressed(window: &Window) -> Vec<KeyCode> {
        // A poll stops at its time budget, so one may not reach the input yet.
        (0..10)
            .flat_map(|_| {
                let events = window.poll_events();
                sleep(Duration::from_millis(2));
                events
            })
            .filter_map(|event| match event {
                WindowEvent::KeyInput {
                    key, pressed: true, ..
                } => Some(key),
                _ => None,
            })
            .collect()
    }

    fn entry_text(entry: *mut c_void) -> String {
        unsafe { CStr::from_ptr(gtk_entry_get_text(entry)) }
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_shortcut_reaches_the_window_and_not_the_child() -> AureaResult<()> {
        let (window, entry) = window_with_field()?;
        window.set_shortcuts(&[(KeyCode::B, Modifiers::default())])?;

        press(&window, GDK_KEY_B);
        assert!(pressed(&window).contains(&KeyCode::B));
        assert_eq!(entry_text(entry), "", "the entry must not see the shortcut");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn typing_still_reaches_a_focused_entry() -> AureaResult<()> {
        let (window, entry) = window_with_field()?;
        window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

        press(&window, GDK_KEY_B);
        let _ = pressed(&window);
        assert_eq!(entry_text(entry), "b");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn keys_that_are_not_shortcuts_are_still_reported() -> AureaResult<()> {
        let (window, _entry) = window_with_field()?;
        window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

        press(&window, GDK_KEY_F6);
        assert!(pressed(&window).contains(&KeyCode::F6));
        Ok(())
    }
}
#[cfg(all(test, target_os = "linux"))]
mod gtk_window_drop_tests {
    //! Dropping a window the platform has already destroyed must be harmless.

    use crate::{AureaResult, Window};
    use std::os::raw::c_void;

    unsafe extern "C" {
        fn gtk_widget_destroy(widget: *mut c_void);
        fn g_log_set_always_fatal(mask: u32) -> u32;
    }

    const G_LOG_LEVEL_CRITICAL: u32 = 1 << 3;

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn dropping_a_window_the_platform_already_closed_is_harmless() -> AureaResult<()> {
        unsafe { g_log_set_always_fatal(G_LOG_LEVEL_CRITICAL) };

        let window = Window::new("already closed", 200, 150)?;
        window.show();

        unsafe { gtk_widget_destroy(window.handle()) };

        drop(window);
        Ok(())
    }
}
#[cfg(all(test, target_os = "linux"))]
mod gtk_hide_on_close_tests {
    //! Closing a hide-on-close window hides it and keeps it; without the flag it closes.

    use crate::lifecycle::LifecycleEvent;
    use crate::{AureaResult, Window};
    use aurea_foundation::WindowEvent;
    use std::os::raw::{c_char, c_void};
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn closing_a_hide_on_close_window_hides_it_and_keeps_it() -> AureaResult<()> {
        let window = Window::new("hide", 200, 150)?;
        let will_close = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&will_close);
        window.on_lifecycle_event(move |event| {
            if matches!(event, LifecycleEvent::WindowWillClose) {
                seen.fetch_add(1, Ordering::SeqCst);
            }
        });
        window.set_hide_on_close(true)?;
        window.show();

        window.request_close();
        let events = window.poll_events();

        assert!(!window.is_visible(), "the window is still shown");
        assert_eq!(will_close.load(Ordering::SeqCst), 1);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, WindowEvent::CloseRequested)),
            "{events:?}"
        );
        window.show();
        assert!(
            window.is_visible(),
            "the hidden window cannot be shown again"
        );
        window.hide();
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn closing_a_window_without_hide_on_close_destroys_it() -> AureaResult<()> {
        let window = Window::new("close", 200, 150)?;
        let will_close = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&will_close);
        window.on_lifecycle_event(move |event| {
            if matches!(event, LifecycleEvent::WindowWillClose) {
                seen.fetch_add(1, Ordering::SeqCst);
            }
        });
        window.show();

        window.request_close();
        window.poll_events();

        assert_eq!(will_close.load(Ordering::SeqCst), 1);
        drop(window);
        Ok(())
    }

    static FINALIZED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn mark_finalized(_data: *mut c_void) {
        FINALIZED.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_closed_window_stays_valid_until_dropped() -> AureaResult<()> {
        unsafe extern "C" {
            fn g_object_set_data_full(
                object: *mut c_void,
                key: *const c_char,
                data: *mut c_void,
                destroy: unsafe extern "C" fn(*mut c_void),
            );
        }
        let window = Window::new("closed", 200, 150)?;
        // runs when the GObject is finalized, not merely destroyed
        unsafe {
            g_object_set_data_full(
                window.handle(),
                c"aurea-test-probe".as_ptr(),
                // null would remove the key instead of setting it
                NonNull::<u8>::dangling().as_ptr().cast(),
                mark_finalized,
            );
        }
        window.show();
        window.request_close();
        window.poll_events();
        assert_eq!(
            FINALIZED.load(Ordering::SeqCst),
            0,
            "GTK freed the window while the Rust handle still held it"
        );
        drop(window);
        assert_eq!(FINALIZED.load(Ordering::SeqCst), 1, "dropping frees it");
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod win32_closed_window_tests {
    //! A window the platform closed is not destroyed again by its drop, and a window that is not
    //! the one a drop was made for is never destroyed by it.

    use super::WindowId;
    use crate::window::native;
    use crate::{AureaResult, Window, WindowEvent};
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsWindow(hwnd: *mut c_void) -> i32;
        fn IsMenu(menu: *mut c_void) -> i32;
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: *mut c_void,
            menu: *mut c_void,
            inst: *mut c_void,
            param: *mut c_void,
        ) -> *mut c_void;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
    }

    fn plain_window() -> *mut c_void {
        let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
        let title: Vec<u16> = "unrelated".encode_utf16().chain(Some(0)).collect();
        unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        }
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_drop_does_not_claim_a_window_that_is_not_its_own() -> AureaResult<()> {
        let window = Window::new("closed", 200, 150)?;
        window.show();
        let closed = window.handle();
        let closed_id = WindowId::of_handle(closed).expect("registered");
        window.request_close();
        let start = Instant::now();
        while unsafe { IsWindow(closed) } != 0 && start.elapsed() < Duration::from_secs(5) {
            window.poll_events();
        }
        assert_eq!(
            unsafe { IsWindow(closed) },
            0,
            "the close did not destroy it"
        );

        let other = plain_window();
        assert!(!other.is_null());
        assert!(
            !native::still_ours(other, closed_id),
            "a window Windows gave the handle to is taken for the closed one"
        );
        unsafe { DestroyWindow(other) };

        let live = Window::new("live", 200, 150)?;
        let live_id = WindowId::of_handle(live.handle()).expect("registered");
        assert!(native::still_ours(live.handle(), live_id));
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_late_drop_leaves_the_events_of_a_window_given_its_handle() -> AureaResult<()> {
        let closed = Window::new("closed", 200, 150)?;
        let closed_handle = closed.handle();
        closed.request_close();
        let start = Instant::now();
        while unsafe { IsWindow(closed_handle) } != 0 && start.elapsed() < Duration::from_secs(5) {
            closed.poll_events();
        }
        assert_eq!(
            unsafe { IsWindow(closed_handle) },
            0,
            "the close did not destroy it"
        );

        // Windows hands a freed handle value out again after many windows; wait for it.
        let mut reused = None;
        for _ in 0..100_000 {
            let other = plain_window();
            unsafe { DestroyWindow(other) };
            if other as usize + 0x10000 == closed_handle as usize {
                reused = Some(Window::new("live", 200, 150)?);
                break;
            }
        }
        // not every Windows build hands the value back in time (a CI runner didn't); the case
        // can't happen then, and `still_ours` is checked on its own above
        let Some(live) = reused else {
            eprintln!("skipped: Windows did not reuse the closed window's handle");
            return Ok(());
        };
        assert_eq!(
            live.handle(),
            closed_handle,
            "the new window got the handle"
        );

        let resized = |events: &[WindowEvent]| {
            events
                .iter()
                .any(|event| matches!(event, WindowEvent::Resized { .. }))
        };
        live.set_size(250, 150);
        assert!(
            resized(&live.poll_events()),
            "the new window gets its events"
        );
        drop(closed);
        live.set_size(300, 150);
        assert!(
            resized(&live.poll_events()),
            "the new window still gets its events once the closed one is dropped"
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_closed_windows_menu_bar_is_destroyed_by_its_drop_alone() -> AureaResult<()> {
        let mut window = Window::new("menu", 200, 150)?;
        let menu = window.create_menu_bar()?.handle();
        let hwnd = window.handle();
        window.request_close();
        let start = Instant::now();
        while unsafe { IsWindow(hwnd) } != 0 && start.elapsed() < Duration::from_secs(5) {
            window.poll_events();
        }
        assert_eq!(unsafe { IsWindow(hwnd) }, 0, "the close did not destroy it");
        assert_ne!(
            unsafe { IsMenu(menu) },
            0,
            "the platform leaves the menu to its MenuBar"
        );
        drop(window);
        assert_eq!(unsafe { IsMenu(menu) }, 0, "the MenuBar destroyed its menu");
        Ok(())
    }
}

#[cfg(all(test, windows, feature = "ime"))]
mod win32_ime_tests {
    //! Input method messages reach the application as preedit and text events.

    use crate::render::Rect;
    use crate::{AureaResult, Window, WindowEvent};
    use std::os::raw::c_void;

    const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
    const WM_IME_COMPOSITION: u32 = 0x010F;
    const WM_CHAR: u32 = 0x0102;
    const GCS_RESULTSTR: isize = 0x0800;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
    }

    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmGetContext(hwnd: *mut c_void) -> *mut c_void;
        fn ImmReleaseContext(hwnd: *mut c_void, imc: *mut c_void) -> i32;
    }

    fn has_context(window: &Window) -> bool {
        let imc = unsafe { ImmGetContext(window.handle()) };
        if imc.is_null() {
            return false;
        }
        unsafe { ImmReleaseContext(window.handle(), imc) };
        true
    }

    fn send(window: &Window, msg: u32, l: isize) {
        unsafe { SendMessageW(window.handle(), msg, 0, l) };
    }

    fn opened() -> AureaResult<Window> {
        let window = Window::new("ime", 300, 200)?;
        window.show();
        let _ = window.poll_events();
        Ok(window)
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn ending_a_composition_clears_the_preedit() -> AureaResult<()> {
        let window = opened()?;
        send(&window, WM_IME_ENDCOMPOSITION, 0);

        let preedits: Vec<_> = window
            .poll_events()
            .into_iter()
            .filter_map(|event| match event {
                WindowEvent::ImePreedit { text, cursor } => Some((text, cursor)),
                _ => None,
            })
            .collect();
        assert_eq!(preedits, [(String::new(), None)]);
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_preedit_clears_once() -> AureaResult<()> {
        let window = opened()?;
        send(&window, WM_IME_ENDCOMPOSITION, 0);
        send(&window, WM_IME_ENDCOMPOSITION, 0);

        let clears = window
            .poll_events()
            .into_iter()
            .filter(|event| matches!(event, WindowEvent::ImePreedit { .. }))
            .count();
        assert_eq!(clears, 1);
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn an_empty_result_types_nothing() -> AureaResult<()> {
        let window = opened()?;
        send(&window, WM_IME_COMPOSITION, GCS_RESULTSTR);

        let typed = window
            .poll_events()
            .into_iter()
            .any(|event| matches!(event, WindowEvent::TextInput { .. }));
        assert!(!typed);
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn the_caret_area_can_be_set() -> AureaResult<()> {
        let window = opened()?;
        window.set_ime_cursor_area(Rect::new(40.0, 20.0, 2.0, 18.0))
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn keeping_the_input_method_out_detaches_it_until_let_back() -> AureaResult<()> {
        let window = opened()?;
        assert!(has_context(&window), "on by default");
        window.set_ime_allowed(false)?;
        assert!(!has_context(&window), "kept out");
        window.set_ime_allowed(true)?;
        assert!(has_context(&window), "let back");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn typed_text_arrives_while_the_input_method_is_out() -> AureaResult<()> {
        let window = opened()?;
        window.set_ime_allowed(false)?;
        for unit in "한a".encode_utf16() {
            unsafe { SendMessageW(window.handle(), WM_CHAR, usize::from(unit), 0) };
        }

        let mut typed = String::new();
        for _ in 0..10 {
            for event in window.poll_events() {
                if let WindowEvent::TextInput { text } = event {
                    typed += &text;
                }
            }
        }
        assert_eq!(typed, "한a");
        Ok(())
    }
}
#[cfg(all(test, windows))]
mod win32_multi_window_tests {
    //! Closing one window must not take the whole application with it.

    use crate::{AureaResult, Window};
    use std::os::raw::c_void;
    use std::ptr::null_mut;
    use std::sync::PoisonError;

    const WM_QUIT: u32 = 0x0012;
    const PM_REMOVE: u32 = 0x0001;

    #[repr(C)]
    #[derive(Default)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn PeekMessageA(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32, remove: u32) -> i32;
    }

    fn quit_was_posted() -> bool {
        let mut msg = Msg {
            hwnd: null_mut(),
            ..Default::default()
        };
        let mut found = false;
        unsafe {
            while PeekMessageA(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    found = true;
                }
            }
        }
        found
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn closing_one_window_leaves_the_others_running() -> AureaResult<()> {
        let first = Window::new("first", 200, 150)?;
        let second = Window::new("second", 200, 150)?;
        first.show();
        second.show();

        assert!(!quit_was_posted(), "nothing has closed yet");

        unsafe { DestroyWindow(first.handle()) };
        assert!(
            !quit_was_posted(),
            "closing the first of two windows ended the loop, so the second \
             window's application would have exited with it"
        );

        unsafe { DestroyWindow(second.handle()) };
        assert!(
            quit_was_posted(),
            "closing the last window should end the loop"
        );

        drop(first);
        drop(second);
        assert_eq!(
            super::PLATFORM
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .windows,
            0
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn each_window_kind_gets_its_own_style() -> AureaResult<()> {
        use crate::WindowType;

        const GWL_STYLE: i32 = -16;
        const GWL_EXSTYLE: i32 = -20;
        const WS_POPUP: u32 = 0x8000_0000;
        const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
        const WS_EX_DLGMODALFRAME: u32 = 0x0000_0001;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindowLongA(hwnd: *mut c_void, index: i32) -> i32;
        }
        let style =
            |w: &Window, index| unsafe { GetWindowLongA(w.handle(), index).cast_unsigned() };

        let normal = Window::new("normal", 200, 150)?;
        let popup = Window::with_type("popup", 200, 150, WindowType::Popup)?;
        let tool = Window::with_type("tool", 200, 150, WindowType::Tool)?;
        let dialog = Window::with_type("dialog", 200, 150, WindowType::Dialog)?;

        assert_eq!(
            style(&normal, GWL_STYLE) & WS_POPUP,
            0,
            "normal is not a popup"
        );
        assert_ne!(
            style(&popup, GWL_STYLE) & WS_POPUP,
            0,
            "a popup is borderless"
        );
        assert_ne!(
            style(&tool, GWL_EXSTYLE) & WS_EX_TOOLWINDOW,
            0,
            "a tool window stays out of the taskbar"
        );
        assert_ne!(
            style(&dialog, GWL_EXSTYLE) & WS_EX_DLGMODALFRAME,
            0,
            "a dialog has a dialog frame"
        );

        let unattached = Window::with_type("sheet", 200, 150, WindowType::Sheet)?;
        drop(unattached);
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod win32_sheet_tests {
    //! A sheet is owned by its parent, centred on it, and blocks only that parent while shown.

    use crate::{AureaResult, Window};
    use std::os::raw::c_void;

    const GWL_EXSTYLE: i32 = -20;
    const GW_OWNER: u32 = 4;
    const WS_EX_APPWINDOW: u32 = 0x0004_0000;

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindow(hwnd: *mut c_void, relation: u32) -> *mut c_void;
        fn IsWindowEnabled(hwnd: *mut c_void) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn GetWindowLongA(hwnd: *mut c_void, index: i32) -> i32;
    }

    fn enabled(handle: *mut c_void) -> bool {
        unsafe { IsWindowEnabled(handle) != 0 }
    }

    fn rect_of(handle: *mut c_void) -> Rect {
        let mut rect = Rect::default();
        unsafe { GetWindowRect(handle, &mut rect) };
        rect
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_sheet_belongs_to_its_parent_and_blocks_only_it() -> AureaResult<()> {
        let parent = Window::new("parent", 400, 300)?;
        parent.show();
        let other = Window::new("other", 200, 150)?;
        other.show();

        let sheet = Window::sheet(&parent, "sheet", 200, 120)?;
        assert_eq!(
            unsafe { GetWindow(sheet.handle(), GW_OWNER) },
            parent.handle(),
            "the parent owns the sheet"
        );
        assert!(!enabled(parent.handle()), "the parent takes no input");
        assert!(enabled(other.handle()), "an unrelated window stays usable");

        let (p, s) = (rect_of(parent.handle()), rect_of(sheet.handle()));
        let centre = |r: &Rect| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let ((px, py), (sx, sy)) = (centre(&p), centre(&s));
        assert!(
            (px - sx).abs() <= 1 && (py - sy).abs() <= 1,
            "centred on the parent: {:?} vs {:?}",
            (px, py),
            (sx, sy)
        );

        let ex = unsafe { GetWindowLongA(sheet.handle(), GWL_EXSTYLE) }.cast_unsigned();
        assert_eq!(ex & WS_EX_APPWINDOW, 0, "no taskbar entry");

        sheet.hide();
        assert!(
            enabled(parent.handle()),
            "hiding the sheet re-enables the parent"
        );
        sheet.show();
        assert!(
            !enabled(parent.handle()),
            "showing it again blocks the parent"
        );

        drop(sheet);
        assert!(
            enabled(parent.handle()),
            "closing the sheet re-enables the parent"
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn the_parent_stays_blocked_while_another_sheet_is_shown() -> AureaResult<()> {
        let parent = Window::new("parent", 400, 300)?;
        parent.show();
        let first = Window::sheet(&parent, "first", 200, 120)?;
        let second = Window::sheet(&parent, "second", 200, 120)?;

        first.hide();
        assert!(
            !enabled(parent.handle()),
            "the second sheet still blocks the parent"
        );
        second.hide();
        assert!(enabled(parent.handle()), "no sheet blocks the parent");
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_sheet_can_be_dropped_after_its_parent() -> AureaResult<()> {
        let parent = Window::new("parent", 400, 300)?;
        parent.show();
        let sheet = Window::sheet(&parent, "sheet", 200, 120)?;
        let blocked = Window::sheet(&parent, "blocked", 200, 120)?;
        drop(parent);
        drop(blocked);
        drop(sheet);
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod gtk_sheet_tests {
    //! A sheet is a modal dialog over its parent, grouped with it, and closing it gives the parent back.

    use crate::lifecycle::LifecycleEvent;
    use crate::{AureaResult, Window};
    use std::env;
    use std::os::raw::{c_char, c_int, c_void};
    use std::ptr::null_mut;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    const GDK_WINDOW_TYPE_HINT_DIALOG: c_int = 1;

    unsafe extern "C" {
        fn gtk_window_get_transient_for(window: *mut c_void) -> *mut c_void;
        fn gtk_window_get_modal(window: *mut c_void) -> c_int;
        fn gtk_window_get_type_hint(window: *mut c_void) -> c_int;
        fn gtk_window_get_skip_taskbar_hint(window: *mut c_void) -> c_int;
        fn gtk_window_get_group(window: *mut c_void) -> *mut c_void;
        fn gtk_window_group_get_current_grab(group: *mut c_void) -> *mut c_void;
        fn gtk_window_get_position(window: *mut c_void, x: *mut c_int, y: *mut c_int);
        fn gtk_window_get_size(window: *mut c_void, width: *mut c_int, height: *mut c_int);
        fn gdk_display_get_default() -> *mut c_void;
        fn g_type_from_name(name: *const c_char) -> usize;
        fn g_type_check_instance_is_a(instance: *mut c_void, iface_type: usize) -> c_int;
    }

    /// Whether GDK runs on X11. Wayland reports window positions as 0,0.
    fn on_x11() -> bool {
        unsafe {
            let display = gdk_display_get_default();
            let x11 = g_type_from_name(c"GdkX11Display".as_ptr());
            !display.is_null() && x11 != 0 && g_type_check_instance_is_a(display, x11) != 0
        }
    }

    fn position(window: *mut c_void) -> (i32, i32) {
        let (mut x, mut y) = (0, 0);
        unsafe { gtk_window_get_position(window, &mut x, &mut y) };
        (x, y)
    }

    fn origin_and_size(window: *mut c_void) -> ((i32, i32), (i32, i32)) {
        let (mut w, mut h) = (0, 0);
        let (x, y) = position(window);
        unsafe { gtk_window_get_size(window, &mut w, &mut h) };
        ((x + w / 2, y + h / 2), (w, h))
    }

    /// Polls until the window's position holds still, or two seconds pass.
    fn settle(polled: &[&Window], window: *mut c_void) {
        let until = Instant::now() + Duration::from_secs(2);
        let (mut last, mut still) = (None, 0);
        while Instant::now() < until && still < 3 {
            for w in polled {
                let _ = w.poll_events();
            }
            let now = position(window);
            still = if last == Some(now) { still + 1 } else { 0 };
            last = Some(now);
            sleep(Duration::from_millis(50));
        }
    }

    /// Waits for the parent's first move or resize, which is the window manager placing it, and
    /// then for its position to hold still. Two seconds at most for the move.
    fn place_parent(parent: &Window) {
        let placed = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&placed);
        parent.on_lifecycle_event(move |event| {
            if matches!(
                event,
                LifecycleEvent::WindowMoved | LifecycleEvent::WindowResized
            ) {
                seen.store(true, Ordering::SeqCst);
            }
        });
        let until = Instant::now() + Duration::from_secs(2);
        while !placed.load(Ordering::SeqCst) && Instant::now() < until {
            let _ = parent.poll_events();
            sleep(Duration::from_millis(10));
        }
        settle(&[parent], parent.handle());
    }

    fn assert_centred(parent: &Window, sheet: &Window, p: *mut c_void, s: *mut c_void) {
        settle(&[parent, sheet], s);
        let ((pcx, pcy), _) = origin_and_size(p);
        let ((scx, scy), _) = origin_and_size(s);
        assert!(
            (pcx - scx).abs() <= 2 && (pcy - scy).abs() <= 2,
            "centred on the parent: ({pcx}, {pcy}) vs ({scx}, {scy})"
        );
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_sheet_is_a_modal_dialog_over_its_parent() -> AureaResult<()> {
        let parent = Window::new("parent", 400, 300)?;
        parent.show();
        let other = Window::new("other", 200, 150)?;
        other.show();

        place_parent(&parent);
        let sheet = Window::sheet(&parent, "sheet", 200, 120)?;
        let _ = parent.poll_events();

        let (p, s, o) = (parent.handle(), sheet.handle(), other.handle());
        unsafe {
            assert_eq!(
                gtk_window_get_transient_for(s),
                p,
                "the sheet is over the parent"
            );
            assert_ne!(gtk_window_get_modal(s), 0, "the sheet is modal");
            assert_eq!(gtk_window_get_type_hint(s), GDK_WINDOW_TYPE_HINT_DIALOG);
            assert_ne!(gtk_window_get_skip_taskbar_hint(s), 0, "no taskbar entry");

            let group = gtk_window_get_group(s);
            assert_eq!(
                group,
                gtk_window_get_group(p),
                "the parent shares the sheet's group"
            );
            assert_ne!(
                gtk_window_get_group(o),
                group,
                "an unrelated window is not blocked"
            );
            assert_eq!(
                gtk_window_group_get_current_grab(group),
                s,
                "the sheet holds the grab"
            );

            // Wayland reports 0,0 for every position, and a tiling WM like sway places dialogs
            // itself, so only a plain X11 session checks centring.
            if on_x11() && env::var_os("SWAYSOCK").is_none() {
                assert_centred(&parent, &sheet, p, s);
            }

            sheet.hide();
            let _ = parent.poll_events();
            assert_ne!(
                gtk_window_group_get_current_grab(group),
                s,
                "closing the sheet releases the grab"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_sheet_outlives_its_parent_until_dropped() -> AureaResult<()> {
        let parent = Window::new("parent", 400, 300)?;
        parent.show();
        let sheet = Window::sheet(&parent, "sheet", 200, 120)?;
        let _ = parent.poll_events();
        let s = sheet.handle();

        // the parent destroys its transient sheet; the handle must stay a live window until dropped
        drop(parent);
        assert_ne!(unsafe { gtk_window_get_group(s) }, null_mut());
        drop(sheet);
        Ok(())
    }
}
#[cfg(all(test, windows, feature = "widgets"))]
mod win32_shortcuts_tests {
    //! Window shortcuts reach the window while a child control has focus.

    use crate::elements::{Container, Element, Orientation, Stack, TextField};
    use crate::{AureaResult, KeyCode, Modifiers, Window, WindowEvent};
    use std::os::raw::c_void;
    use std::thread::sleep;
    use std::time::Duration;

    const WM_KEYDOWN: u32 = 0x0100;
    const VK_F5: usize = 0x74;
    const VK_F6: usize = 0x75;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
    }

    fn window_with_field() -> AureaResult<(Window, *mut c_void)> {
        let mut window = Window::new("shortcuts", 300, 200)?;
        let field = TextField::new()?;
        let child = field.handle();
        let mut stack = Stack::new(Orientation::Vertical)?;
        stack.add(field)?;
        window.set_content(stack)?;
        window.show();
        let _ = window.poll_events();
        Ok((window, child))
    }

    fn key_down_to(child: *mut c_void, vk: usize) {
        unsafe { PostMessageW(child, WM_KEYDOWN, vk, 0) };
    }

    fn pressed(window: &Window) -> Vec<KeyCode> {
        // A poll stops at its time budget, so one may not reach the input yet.
        (0..10)
            .flat_map(|_| {
                let events = window.poll_events();
                sleep(Duration::from_millis(2));
                events
            })
            .filter_map(|event| match event {
                WindowEvent::KeyInput {
                    key, pressed: true, ..
                } => Some(key),
                _ => None,
            })
            .collect()
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_shortcut_typed_into_a_child_reaches_the_window() -> AureaResult<()> {
        let (window, child) = window_with_field()?;
        window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

        key_down_to(child, VK_F5);
        assert_eq!(pressed(&window), [KeyCode::F5]);
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn other_keys_stay_with_the_child() -> AureaResult<()> {
        let (window, child) = window_with_field()?;
        window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

        key_down_to(child, VK_F6);
        assert!(!pressed(&window).contains(&KeyCode::F6));
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn clearing_shortcuts_gives_keys_back() -> AureaResult<()> {
        let (window, child) = window_with_field()?;
        window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;
        window.set_shortcuts(&[])?;

        key_down_to(child, VK_F5);
        assert!(!pressed(&window).contains(&KeyCode::F5));
        Ok(())
    }
}
#[cfg(all(test, windows))]
mod win32_occlusion_tests {
    use crate::{AureaResult, Occlusion, Window, WindowEvent};
    use std::os::raw::{c_int, c_void};
    use std::process::{Child, Command, Stdio};
    use std::ptr::null_mut;
    use std::thread::sleep;
    use std::time::Duration;

    const SW_MINIMIZE: c_int = 6;
    const SW_RESTORE: c_int = 9;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn ShowWindow(hwnd: *mut c_void, cmd: c_int) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            after: *mut c_void,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            flags: u32,
        ) -> i32;
    }

    unsafe extern "C" {
        fn ng_windows_occlusion_level(visible: i64, total: i64) -> c_int;
    }

    #[test]
    fn levels_split_at_a_thousandth() {
        let level = |visible, total| unsafe { ng_windows_occlusion_level(visible, total) };
        assert_eq!(level(1000, 1000), 0);
        assert_eq!(level(999, 1000), 0);
        assert_eq!(level(998, 1000), 1);
        assert_eq!(level(2, 1000), 1);
        assert_eq!(level(1, 1000), 2);
        assert_eq!(level(0, 0), 0, "an empty window is not hidden");
    }

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
    }

    /// Puts `window` above everything else open on the desktop, so the user's windows do not
    /// cover it.
    fn on_top(window: &Window) {
        const HWND_TOPMOST: isize = -1;
        unsafe {
            SetWindowPos(
                window.handle(),
                HWND_TOPMOST as *mut c_void,
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE,
            )
        };
        let _ = window.poll_events();
    }

    /// A topmost window of another process over `(x, y, w, h)` in screen pixels, until dropped.
    fn cover(x: i32, y: i32, w: i32, h: i32) -> Child {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object Windows.Forms.Form;              $f.FormBorderStyle = 'None'; $f.StartPosition = 'Manual'; $f.TopMost = $true;              $f.ShowInTaskbar = $false; $f.Location = New-Object Drawing.Point({x},{y});              $f.Size = New-Object Drawing.Size({w},{h}); $f.ShowDialog()"
        );
        Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("powershell")
    }

    /// Polls until `window` says it changed to `want`, for up to 30 seconds. A cold powershell on
    /// CI takes seconds to show its window.
    fn wait_for(window: &Window, want: Occlusion) -> bool {
        for _ in 0..600 {
            let heard = window.poll_events();
            if heard
                .iter()
                .any(|e| matches!(e, WindowEvent::OcclusionChanged(level) if *level == want))
            {
                return true;
            }
            sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    #[ignore = "creates native windows and a powershell window; run with --ignored"]
    fn another_apps_window_covers_part_then_all() -> AureaResult<()> {
        let window = Window::new("covered", 300, 200)?;
        window.show();
        let _ = window.poll_events();
        on_top(&window);
        let mut r = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe { GetWindowRect(window.handle(), &raw mut r) };
        let (w, h) = (r.right - r.left, r.bottom - r.top);

        let mut half = cover(r.left, r.top, w / 2, h);
        let partly = wait_for(&window, Occlusion::PartlyCovered);
        let _ = half.kill();
        let _ = half.wait();
        assert!(partly, "half covered");

        let mut all = cover(r.left - 20, r.top - 20, w + 40, h + 40);
        let covered = wait_for(&window, Occlusion::Covered);
        let _ = all.kill();
        let _ = all.wait();
        assert!(covered, "all covered");
        assert!(wait_for(&window, Occlusion::Visible), "uncovered again");
        // this app's own windows cover too: out of the way of the next test.
        window.hide();
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn minimized_and_off_screen_windows_are_covered() -> AureaResult<()> {
        let window = Window::new("occlusion", 300, 200)?;
        window.show();
        let _ = window.poll_events();
        on_top(&window);
        assert_eq!(window.occlusion(), Occlusion::Visible);

        unsafe { ShowWindow(window.handle(), SW_MINIMIZE) };
        let heard = window.poll_events();
        assert_eq!(window.occlusion(), Occlusion::Covered);
        assert!(
            heard
                .iter()
                .any(|e| matches!(e, WindowEvent::OcclusionChanged(Occlusion::Covered))),
            "{heard:?}"
        );

        unsafe { ShowWindow(window.handle(), SW_RESTORE) };
        let _ = window.poll_events();
        assert_eq!(window.occlusion(), Occlusion::Visible);

        unsafe {
            SetWindowPos(
                window.handle(),
                null_mut(),
                -20000,
                -20000,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER,
            )
        };
        assert_eq!(window.occlusion(), Occlusion::Covered);
        window.hide();
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod win32_wheel_tests {
    use crate::{AureaResult, ScrollEvent, Window, WindowEvent};
    use std::os::raw::c_void;

    const WM_MOUSEWHEEL: u32 = 0x020A;
    const MK_SHIFT: usize = 0x0004;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
    }

    /// One notch towards the user (down), with `keys` held.
    fn wheel_down(window: &Window, keys: usize) -> Vec<(f64, f64)> {
        let notch = usize::from(120u16.wrapping_neg()) << 16;
        unsafe { SendMessageW(window.handle(), WM_MOUSEWHEEL, notch | keys, 0) };
        window
            .poll_events()
            .into_iter()
            .filter_map(|event| match event {
                WindowEvent::Scroll(ScrollEvent { clicks, .. }) => clicks,
                _ => None,
            })
            .collect()
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn shift_turns_the_wheel_sideways() -> AureaResult<()> {
        let window = Window::new("wheel", 300, 200)?;
        window.show();
        let _ = window.poll_events();
        assert_eq!(wheel_down(&window, 0), [(0.0, -1.0)]);
        assert_eq!(
            wheel_down(&window, MK_SHIFT),
            [(1.0, 0.0)],
            "down goes right"
        );
        Ok(())
    }
}

#[cfg(all(test, windows, feature = "text-input"))]
mod win32_text_input_tests {
    //! Text typed in any script has to arrive intact.

    use crate::{AureaResult, Window, WindowEvent};
    use std::os::raw::c_void;
    use std::thread::sleep;
    use std::time::Duration;

    const WM_CHAR: u32 = 0x0102;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
    }

    fn type_unit(window: &Window, unit: u16) {
        unsafe { SendMessageW(window.handle(), WM_CHAR, unit as usize, 0) };
    }

    fn typed_text(window: &Window) -> String {
        // A poll stops at its time budget, so one may not reach the input yet.
        (0..10)
            .flat_map(|_| {
                let events = window.poll_events();
                sleep(Duration::from_millis(2));
                events
            })
            .filter_map(|event| match event {
                WindowEvent::TextInput { text } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn text_outside_the_ansi_codepage_arrives_intact() -> AureaResult<()> {
        let window = Window::new("text", 300, 200)?;
        window.show();
        let _ = window.poll_events();

        type_unit(&window, 0xD55C);
        type_unit(&window, 0x0416);

        assert_eq!(typed_text(&window), "한Ж");
        Ok(())
    }

    /// A focused canvas gets keys through the message loop, as dispatched `WM_CHAR`s.
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn text_typed_into_a_canvas_arrives_intact() -> AureaResult<()> {
        use crate::elements::Element;
        use crate::render::{Canvas, RendererBackend};

        let mut window = Window::new("canvas text", 300, 200)?;
        let canvas = Canvas::new(200, 100, RendererBackend::Cpu)?;
        let handle = canvas.handle();
        window.set_content(canvas)?;
        window.show();
        let _ = window.poll_events();

        // Thai and an emoji sit outside every East Asian ANSI code page.
        for unit in "가ก😀".encode_utf16() {
            unsafe { PostMessageW(handle, WM_CHAR, usize::from(unit), 0) };
        }

        assert_eq!(typed_text(&window), "가ก😀");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn plain_ascii_still_arrives() -> AureaResult<()> {
        let window = Window::new("text", 300, 200)?;
        window.show();
        let _ = window.poll_events();

        for unit in "Hi!".encode_utf16() {
            type_unit(&window, unit);
        }

        assert_eq!(typed_text(&window), "Hi!");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_surrogate_pair_arrives_as_one_character() -> AureaResult<()> {
        let window = Window::new("text", 300, 200)?;
        window.show();
        let _ = window.poll_events();

        for unit in "\u{1F600}".encode_utf16() {
            type_unit(&window, unit);
        }

        assert_eq!(typed_text(&window), "\u{1F600}");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_window_title_keeps_its_script() -> AureaResult<()> {
        const WM_GETTEXT: u32 = 0x000D;

        let window = Window::new("한글 제목", 300, 200)?;
        window.set_title("Ω 제목 テスト")?;

        let mut buf = [0u16; 64];
        let len = unsafe {
            SendMessageW(
                window.handle(),
                WM_GETTEXT,
                buf.len(),
                buf.as_mut_ptr() as isize,
            )
        };
        let len = usize::try_from(len).unwrap_or(0);

        assert_eq!(String::from_utf16_lossy(&buf[..len]), "Ω 제목 テスト");
        Ok(())
    }
}

#[cfg(test)]
mod custom_cursor_tests {
    use super::*;
    use crate::render::Image;

    #[test]
    #[ignore = "creates a native window; run on the platform UI thread"]
    fn custom_cursors_replace_release_and_validate_pixels() -> AureaResult<()> {
        let window = Window::new("cursor lifecycle", 80, 80)?;
        let image = Image::new(16, 16, [255, 0, 0, 128].repeat(256));
        assert!(window.set_cursor_image(&image, (16, 0)).is_err());
        assert!(
            window
                .set_cursor_image(&Image::new(16, 16, vec![0; 4]), (0, 0))
                .is_err()
        );
        #[cfg(windows)]
        let before = handles();
        for _ in 0..300 {
            window.set_cursor_image(&image, (8, 8))?;
            window.set_cursor_image(&image, (0, 0))?;
            window.set_cursor(CursorIcon::ResizeNwSe)?;
            window.set_cursor(CursorIcon::ResizeNeSw)?;
        }
        #[cfg(windows)]
        assert!(handles() <= before + 2, "native cursor objects leaked");
        window.set_cursor_image(&image, (8, 8))?;
        drop(window);
        #[cfg(windows)]
        assert!(
            handles() <= before + 2,
            "window destruction leaked its cursor"
        );
        Ok(())
    }

    #[cfg(windows)]
    fn handles() -> u32 {
        use std::ffi::c_void;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetGuiResources(process: *mut c_void, flags: u32) -> u32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
        }
        unsafe { GetGuiResources(GetCurrentProcess(), 1) }
    }
}
#[cfg(all(test, windows, feature = "widgets"))]
mod win32_size_tests {
    //! A window asked to be bigger than its work area.

    use crate::{AureaResult, Window};
    use std::os::raw::c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn an_oversized_window_fits_its_work_area() -> AureaResult<()> {
        #[repr(C)]
        struct MonitorInfo {
            size: u32,
            monitor: Rect,
            work: Rect,
            flags: u32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
            fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
            fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        }
        const MONITOR_DEFAULTTONEAREST: u32 = 2;
        let window = Window::new("oversized", 20_000, 20_000)?;
        let mut info = MonitorInfo {
            size: u32::try_from(size_of::<MonitorInfo>()).unwrap_or(0),
            monitor: Rect::default(),
            work: Rect::default(),
            flags: 0,
        };
        let mut outer = Rect::default();
        unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(window.handle, MONITOR_DEFAULTTONEAREST),
                &mut info,
            );
            GetWindowRect(window.handle, &mut outer);
        }
        let work = info.work;
        assert!(
            outer.left >= work.left
                && outer.top >= work.top
                && outer.right <= work.right
                && outer.bottom <= work.bottom,
            "{:?} outside {:?}",
            (outer.left, outer.top, outer.right, outer.bottom),
            (work.left, work.top, work.right, work.bottom)
        );
        Ok(())
    }

    #[test]
    #[cfg(all(feature = "menu", feature = "widgets"))]
    #[ignore = "creates a native window; run with --ignored"]
    fn content_fills_the_area_below_the_menu_bar() -> AureaResult<()> {
        use crate::Label;
        #[repr(C)]
        #[derive(Default)]
        struct Point {
            x: i32,
            y: i32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
            fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
            fn ClientToScreen(hwnd: *mut c_void, point: *mut Point) -> i32;
            fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
        }
        const GW_CHILD: u32 = 5;
        let mut window = Window::new("menu content", 300, 200)?;
        window
            .create_menu_bar()?
            .add_submenu("File")?
            .add_item("Quit", || {})?;
        window.set_content(Label::new("body")?)?;
        window.show();
        let _ = window.poll_events();
        let content = unsafe { GetWindow(window.handle, GW_CHILD) };
        assert!(!content.is_null());
        let (mut client, mut placed) = (Rect::default(), Rect::default());
        let mut origin = Point::default();
        unsafe {
            GetClientRect(window.handle, &mut client);
            GetWindowRect(content, &mut placed);
            ClientToScreen(window.handle, &mut origin);
        }
        assert_eq!(
            (placed.left, placed.top),
            (origin.x, origin.y),
            "at the client's corner"
        );
        assert_eq!(
            (placed.right - placed.left, placed.bottom - placed.top),
            (client.right, client.bottom),
            "and as big as it"
        );
        Ok(())
    }
}
#[cfg(all(test, target_os = "linux", feature = "ime"))]
mod gtk_ime_tests {
    use crate::elements::Label;
    use crate::{AureaResult, Window, WindowEvent};
    use std::os::raw::{c_char, c_int, c_void};
    use std::thread::sleep;
    use std::time::Duration;

    const GDK_KEY_PRESS: i32 = 8;
    const GDK_KEY_A: u32 = 0x061;

    #[repr(C)]
    struct GdkEventKey {
        kind: i32,
        window: *mut c_void,
        send_event: i8,
        time: u32,
        state: u32,
        keyval: u32,
        length: i32,
        string: *mut c_char,
        hardware_keycode: u16,
        group: u8,
        is_modifier: u32,
    }

    unsafe extern "C" {
        fn ng_linux_content_origin(window: *mut c_void, x: *mut c_int, y: *mut c_int);
        fn ng_linux_ime_active(window: *mut c_void) -> c_int;
        fn ng_linux_ime_composing(window: *mut c_void) -> c_int;
        fn gtk_container_check_resize(container: *mut c_void);
        fn gtk_widget_get_window(widget: *mut c_void) -> *mut c_void;
        fn gdk_event_new(kind: i32) -> *mut GdkEventKey;
        fn gdk_event_free(event: *mut GdkEventKey);
        fn gtk_main_do_event(event: *mut GdkEventKey);
        fn g_object_ref(object: *mut c_void) -> *mut c_void;
        fn g_strdup(text: *const c_char) -> *mut c_char;
    }

    #[test]
    #[cfg(feature = "menu")]
    #[ignore = "creates a native window; run with --ignored"]
    fn the_caret_area_counts_from_below_the_menu_bar() -> AureaResult<()> {
        let origin = |menu: bool| -> AureaResult<(c_int, c_int)> {
            let mut window = Window::new("ime menu", 300, 200)?;
            if menu {
                window
                    .create_menu_bar()?
                    .add_submenu("File")?
                    .add_item("Quit", || {})?;
            }
            window.set_content(Label::new("body")?)?;
            window.show();
            let _ = window.poll_events();
            // Mapping can precede GTK's next layout tick. Compare allocated
            // content origins, not a child's initial (-1, -1) allocation.
            unsafe { gtk_container_check_resize(window.handle()) };
            let (mut x, mut y) = (0, 0);
            unsafe { ng_linux_content_origin(window.handle(), &mut x, &mut y) };
            Ok((x, y))
        };
        let (plain_x, plain_y) = origin(false)?;
        let (menu_x, menu_y) = origin(true)?;
        assert_eq!(menu_x, plain_x);
        assert!(
            menu_y > plain_y,
            "menu bar pushes content down: {plain_y} -> {menu_y}"
        );
        Ok(())
    }

    fn opened() -> AureaResult<Window> {
        let window = Window::new("ime keys", 300, 200)?;
        window.show();
        for _ in 0..100 {
            let _ = window.poll_events();
            if !unsafe { gtk_widget_get_window(window.handle()) }.is_null() {
                break;
            }
            sleep(Duration::from_millis(5));
        }
        Ok(window)
    }

    fn press_a(window: &Window) {
        unsafe {
            let event = gdk_event_new(GDK_KEY_PRESS);
            (*event).window = g_object_ref(gtk_widget_get_window(window.handle()));
            (*event).send_event = 1;
            (*event).keyval = GDK_KEY_A;
            (*event).length = 1;
            (*event).string = g_strdup(c"a".as_ptr());
            gtk_main_do_event(event);
            gdk_event_free(event);
        }
    }

    fn typed(window: &Window) -> Vec<String> {
        let mut texts = Vec::new();
        for _ in 0..10 {
            for event in window.poll_events() {
                if let WindowEvent::TextInput { text } = event {
                    texts.push(text);
                }
            }
            sleep(Duration::from_millis(2));
        }
        texts
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn keys_skip_the_input_method_while_it_is_out() -> AureaResult<()> {
        let window = opened()?;
        let handle = window.handle();
        assert_eq!(unsafe { ng_linux_ime_active(handle) }, 1, "on by default");

        window.set_ime_allowed(false)?;
        assert_eq!(unsafe { ng_linux_ime_active(handle) }, 0, "kept out");
        press_a(&window);
        assert_eq!(typed(&window), ["a"]);
        assert_eq!(
            unsafe { ng_linux_ime_composing(handle) },
            0,
            "nothing composes"
        );
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn the_input_method_comes_back_after_it_is_let_back() -> AureaResult<()> {
        let window = opened()?;
        let handle = window.handle();
        window.set_ime_allowed(false)?;
        window.set_ime_allowed(true)?;
        assert_eq!(unsafe { ng_linux_ime_active(handle) }, 1, "let back");
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod win32_placement_tests {
    use super::*;
    use crate::beep;

    unsafe extern "system" {
        fn IsZoomed(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn placement_comes_back_and_a_hidden_window_maximizes_when_shown() -> AureaResult<()> {
        const SW_RESTORE: i32 = 9;
        let window = Window::new("placed", 300, 200)?;
        window.hide();
        let want = WindowPlacement {
            x: 120,
            y: 140,
            width: 420,
            height: 330,
            maximized: true,
            minimized: false,
        };
        window.set_placement(&want)?;
        assert!(!window.is_visible(), "stays hidden");
        assert_eq!(window.placement()?, want);
        window.show();
        let _ = window.poll_events();
        assert_ne!(unsafe { IsZoomed(window.handle()) }, 0, "maximized on show");
        assert_eq!(window.placement()?, want, "the restored rect is kept");
        unsafe { ShowWindow(window.handle(), SW_RESTORE) };
        let _ = window.poll_events();
        let restored = window.placement()?;
        assert!(!restored.maximized);
        assert_eq!((restored.x, restored.y), (120, 140));
        assert_eq!((restored.width, restored.height), (420, 330));

        // a monitor that is gone: Windows brings it back on screen
        window.set_placement(&WindowPlacement {
            x: -40_000,
            y: -40_000,
            maximized: false,
            ..want
        })?;
        let back = window.placement()?;
        assert!(back.x > -10_000 && back.y > -10_000, "{back:?}");
        window.hide();
        Ok(())
    }

    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_window_behind_can_ask_for_attention() -> AureaResult<()> {
        let window = Window::new("bell", 200, 100)?;
        window.request_attention(false)?;
        window.request_attention(true)?;
        // a remote session may not say
        if let Some(rate) = window.refresh_rate() {
            assert!((24.0..1000.0).contains(&rate), "{rate}");
        }
        beep();
        window.hide();
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod gtk_canvas_size_tests {
    //! A canvas is its first size as a preference, not a floor.

    use crate::render::{Canvas, RendererBackend};
    use crate::{AureaResult, Window};
    use std::process::Command;
    use std::thread::sleep;
    use std::time::Duration;

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_window_with_a_canvas_shrinks_below_the_canvas() -> AureaResult<()> {
        let mut window = Window::new("canvas shrink", 800, 600)?;
        window.set_content(Canvas::new(800, 600, RendererBackend::Cpu)?)?;
        window.show();
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        window.set_size(300, 200);
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(window.size(), (300, 200));
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn placement_follows_a_size_set_after_a_canvas_opened_larger() -> AureaResult<()> {
        use crate::WindowPlacement;
        let window = Window::new("placed small", 800, 560)?;
        // as a canvas's first size holds the window: it opens at the minimum, not the size placed
        window.set_min_size(920, 620)?;
        window.set_placement(&WindowPlacement {
            x: 40,
            y: 40,
            width: 800,
            height: 560,
            maximized: false,
            minimized: false,
        })?;
        window.show();
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(window.size(), (920, 620), "opens at the minimum");
        window.set_size(1000, 700);
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(window.size(), (1000, 700));
        let placed = window.placement()?;
        assert_eq!((placed.width, placed.height), (1000, 700), "{placed:?}");
        Ok(())
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn placement_after_show_follows_moves_when_the_size_was_clamped() -> AureaResult<()> {
        use crate::WindowPlacement;
        let window = Window::new("placed clamped", 800, 560)?;
        window.set_min_size(400, 300)?;
        window.show();
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        // under sway a tiled window takes its tile's size; outside sway this finds no swaymsg
        let _ = Command::new("swaymsg")
            .arg("[title=\"placed clamped\"] floating enable")
            .output();
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        // asked below the minimum: the size given back is the minimum, not the one asked
        window.set_placement(&WindowPlacement {
            x: 40,
            y: 40,
            width: 200,
            height: 150,
            maximized: false,
            minimized: false,
        })?;
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(window.size(), (400, 300), "the minimum wins");
        window.set_size(700, 500);
        window.set_position(60, 80);
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        let placed = window.placement()?;
        assert_eq!((placed.width, placed.height), (700, 500), "{placed:?}");
        assert_eq!((placed.x, placed.y), window.position(), "{placed:?}");
        Ok(())
    }

    #[cfg(feature = "widgets")]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_window_with_an_image_view_shrinks_below_its_start() -> AureaResult<()> {
        use crate::elements::ImageView;
        let mut window = Window::new("image shrink", 400, 300)?;
        window.set_content(ImageView::new()?)?;
        window.show();
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        window.set_size(120, 100);
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(window.size(), (120, 100), "the 200x150 start is no floor");
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux", feature = "widgets"))]
mod gtk_stack_growth_tests {
    //! A native text field does not make its unweighted stack grow: the weighted canvas keeps the room.

    use crate::elements::{Container, Orientation, Stack, TextField};
    use crate::render::{Canvas, RendererBackend};
    use crate::{AureaResult, Window};
    use std::thread::sleep;
    use std::time::Duration;

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_text_field_in_an_unweighted_stack_leaves_the_canvas_the_room() -> AureaResult<()> {
        let mut window = Window::new("stack growth", 900, 400)?;
        let canvas = Canvas::new(100, 100, RendererBackend::Cpu)?;
        let mut row = Stack::new(Orientation::Horizontal)?;
        row.add_weighted(canvas.clone(), 1.0)?;
        let mut panel = Stack::new(Orientation::Vertical)?;
        panel.add(TextField::new()?)?;
        row.add(panel)?;
        window.set_content(row)?;
        window.show();
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        window.set_size(1000, 400);
        for _ in 0..60 {
            let _ = window.poll_events();
            sleep(Duration::from_millis(5));
        }
        let (width, _) = canvas.size();
        assert!(width >= 600, "the canvas got {width} of 1000 pixels");
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod gtk_sway_size_tests {
    //! Sizes as a tiling compositor sets them, on Wayland or XWayland. Run with linux-sway.sh.

    use crate::render::{Canvas, RendererBackend};
    use crate::{AureaResult, Window, WindowEvent, WindowPlacement};
    use std::env;
    use std::process::Command;
    use std::thread::sleep;
    use std::time::Duration;

    /// sway's tree, with the spaces of its pretty print removed; None outside sway.
    fn sway_tree() -> Option<String> {
        env::var_os("SWAYSOCK")?;
        let out = Command::new("swaymsg")
            .args(["-t", "get_tree"])
            .output()
            .ok()?;
        Some(
            String::from_utf8_lossy(&out.stdout)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect(),
        )
    }

    fn sway(command: &str) {
        let _ = Command::new("swaymsg").arg(command).output();
    }

    /// The rect sway gives the window titled `title`.
    fn sway_rect(title: &str) -> Option<(i32, i32, i32, i32)> {
        let tree = sway_tree()?;
        let at = tree.find(&format!("\"name\":\"{title}\""))?;
        // a node's own rect comes before its name
        let start = tree[..at].rfind("\"rect\":{")? + "\"rect\":".len();
        let object = &tree[start..];
        let end = object.find('}')?;
        let values: Vec<i32> = object[1..end]
            .split(',')
            .filter_map(|field| field.split(':').nth(1)?.parse().ok())
            .collect();
        match values[..] {
            [x, y, width, height] => Some((x, y, width, height)),
            _ => None,
        }
    }

    fn sway_size(title: &str) -> Option<(u32, u32)> {
        let (_, _, width, height) = sway_rect(title)?;
        Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
    }

    /// Lets the window's events arrive for a while, and returns them.
    fn settle(window: &Window) -> Vec<WindowEvent> {
        let mut events = Vec::new();
        for _ in 0..60 {
            events.extend(window.poll_events());
            sleep(Duration::from_millis(5));
        }
        events
    }

    fn shown(title: &str, width: i32, height: i32) -> AureaResult<Window> {
        let window = Window::new(title, width, height)?;
        window.show();
        settle(&window);
        Ok(window)
    }

    /// The last `Resized` as (width, height, canvas width, canvas height).
    fn last_resize(events: &[WindowEvent]) -> Option<(u32, u32, u32, u32)> {
        events.iter().rev().find_map(|event| match event {
            WindowEvent::Resized {
                width,
                height,
                canvas_width,
                canvas_height,
                ..
            } => Some((*width, *height, *canvas_width, *canvas_height)),
            _ => None,
        })
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_split_gives_each_window_its_tile() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("split-a", 600, 400)?;
        let b = shown("split-b", 600, 400)?;
        let events = settle(&a);
        let (width, height) = a.size();
        assert_eq!(sway_size("split-a"), Some((width, height)));
        assert_eq!(sway_size("split-b"), Some(b.size()));
        assert_eq!(
            last_resize(&events).map(|r| (r.0, r.1)),
            Some((width, height)),
            "{events:?}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_closed_sibling_hands_its_space_back() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("close-a", 600, 400)?;
        let b = shown("close-b", 600, 400)?;
        settle(&a);
        sway("[title=\"close-b\"] kill");
        let events = settle(&a);
        drop(b);
        let (width, height) = a.size();
        assert_eq!(sway_size("close-a"), Some((width, height)));
        assert_eq!(
            last_resize(&events).map(|r| (r.0, r.1)),
            Some((width, height)),
            "{events:?}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_size_asked_for_while_tiled_reports_the_tile() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("refused-a", 600, 400)?;
        let _b = shown("refused-b", 600, 400)?;
        a.set_size(900, 700);
        settle(&a);
        assert_eq!(sway_size("refused-a"), Some(a.size()));
        assert_ne!(a.size(), (900, 700));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_minimum_wider_than_the_tile_reports_the_tile() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("min-a", 600, 400)?;
        let _b = shown("min-b", 600, 400)?;
        a.set_min_size(800, 300)?;
        settle(&a);
        assert_eq!(sway_size("min-a"), Some(a.size()));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_placement_on_a_floating_window_is_the_size_asked() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("place-a", 600, 400)?;
        sway("[title=\"place-a\"] floating enable");
        settle(&a);
        a.set_placement(&WindowPlacement {
            x: 10,
            y: 20,
            width: 500,
            height: 300,
            maximized: false,
            minimized: false,
        })?;
        settle(&a);
        assert_eq!(a.size(), (500, 300));
        assert_eq!(sway_size("place-a"), Some((500, 300)));
        let placed = a.placement()?;
        assert_eq!((placed.width, placed.height), (500, 300));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_placement_keeps_the_size_asked_when_maximized() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("max-a", 600, 400)?;
        sway("[title=\"max-a\"] floating enable");
        settle(&a);
        let rect = |width, height, maximized| WindowPlacement {
            x: 10,
            y: 20,
            width,
            height,
            maximized,
            minimized: false,
        };
        a.set_placement(&rect(500, 300, false))?;
        settle(&a);
        a.set_placement(&rect(700, 500, true))?;
        settle(&a);
        // sway can ignore the maximize and keep the old size, which is then the normal size
        let want = if a.size() == (500, 300) {
            (500, 300)
        } else {
            (700, 500)
        };
        let placed = a.placement()?;
        assert_eq!((placed.width, placed.height), want, "{placed:?}");
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_size_asked_for_while_tiled_is_not_applied_when_floated() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("held-a", 600, 400)?;
        let _b = shown("held-b", 600, 400)?;
        a.set_size(900, 700);
        settle(&a);
        sway("[title=\"held-a\"] floating enable");
        settle(&a);
        let (width, height) = a.size();
        assert_ne!((width, height), (900, 700), "the refused request came back");
        assert_eq!(sway_size("held-a"), Some((width, height)));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn a_canvas_window_shrinks_into_its_tile() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let mut window = Window::new("canvas-tile", 800, 600)?;
        window.set_content(Canvas::new(800, 600, RendererBackend::Cpu)?)?;
        window.show();
        settle(&window);
        let _b = shown("canvas-tile-b", 600, 400)?;
        let (a_width, _) = sway_size("canvas-tile").unwrap_or_default();
        let (b_width, _) = sway_size("canvas-tile-b").unwrap_or_default();
        sway("[title=\"canvas-tile-b\"] focus");
        sway(&format!("resize set width {} px", a_width + b_width - 400));
        settle(&window);
        let (width, height) = window.size();
        let scale = window.scale_factor().round() as u32;
        assert_eq!(sway_size("canvas-tile"), Some((width, height)));
        assert_eq!(width, 400);
        assert_eq!(window.canvas_size(), (width * scale, height * scale));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn a_floating_canvas_window_can_be_smaller_than_its_canvas() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let mut window = Window::new("canvas-float", 800, 600)?;
        window.set_content(Canvas::new(800, 600, RendererBackend::Cpu)?)?;
        window.show();
        settle(&window);
        sway("[title=\"canvas-float\"] floating enable");
        settle(&window);
        sway("[title=\"canvas-float\"] resize set width 400 px height 300 px");
        settle(&window);
        assert_eq!(window.size(), (400, 300));
        assert_eq!(sway_size("canvas-float"), Some((400, 300)));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    fn fullscreen_keeps_the_floating_size_for_the_restore() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let a = shown("full-a", 600, 400)?;
        sway("[title=\"full-a\"] floating enable");
        settle(&a);
        a.set_placement(&WindowPlacement {
            x: 10,
            y: 20,
            width: 500,
            height: 300,
            maximized: false,
            minimized: false,
        })?;
        settle(&a);
        sway("[title=\"full-a\"] fullscreen enable");
        let events = settle(&a);
        assert_eq!(a.size(), sway_size("full-a").unwrap_or_default());
        assert_ne!(a.size(), (500, 300), "{events:?}");
        let placed = a.placement()?;
        assert_eq!((placed.width, placed.height), (500, 300), "{placed:?}");
        sway("[title=\"full-a\"] fullscreen disable");
        settle(&a);
        assert_eq!(a.size(), (500, 300));
        Ok(())
    }

    #[test]
    #[ignore = "needs sway; run through linux-sway.sh"]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn the_canvas_follows_the_tile_at_the_output_scale() -> AureaResult<()> {
        if sway_tree().is_none() {
            return Ok(());
        }
        let mut window = Window::new("canvas-a", 600, 400)?;
        window.set_content(Canvas::new(200, 100, RendererBackend::Cpu)?)?;
        window.show();
        settle(&window);
        let _b = shown("canvas-b", 600, 400)?;
        let events = settle(&window);
        let (width, height) = window.size();
        let scale = window.scale_factor();
        let canvas = window.canvas_size();
        assert_eq!(sway_size("canvas-a"), Some((width, height)));
        assert_eq!(
            canvas,
            (
                (width as f32 * scale).round() as u32,
                (height as f32 * scale).round() as u32
            )
        );
        assert_eq!(
            last_resize(&events),
            Some((width, height, canvas.0, canvas.1)),
            "{events:?}"
        );
        Ok(())
    }
}
