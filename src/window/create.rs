//! Making a window, and taking it down with the platform handle it owns.

use super::close::CloseFlags;
use super::sheet::native_sheet;
use super::{Window, WindowId, WindowType, lifecycle, native, proxy};
use crate::ffi::c_title;
use crate::ffi::ng_platform_request_frame;
use crate::ffi::*;
use crate::input::gamepad::{forget_window, watch_window};
use crate::lifecycle::{register_lifecycle_callback, unregister_lifecycle_callback};
#[cfg(feature = "wgpu")]
use crate::platform::handles::native_handle_from_window_ptr;
use crate::platform::ui_thread;
use crate::registry::window::{
    register_event_queue, register_update_callbacks, scale_factor_changed,
    unregister_event_callbacks, unregister_event_queue, unregister_update_callbacks,
};
use crate::{AureaError, AureaResult};
use aurea_foundation::CapabilityChecker;
use aurea_foundation::{DesktopPlatform, Platform};
use aurea_runtime::EventQueue;
use aurea_runtime::{DamageRegion, FrameScheduler};
use log::info;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use std::ptr::null_mut;
use std::sync::PoisonError;
use std::{
    os::raw::c_void,
    sync::{Arc, LazyLock, Mutex, OnceLock},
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

    pub(super) fn create(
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

    /// The platform's window object: an `HWND` on Windows, an `NSWindow` on macOS, a `GtkWindow`
    /// on Linux. The window owns it, so the caller must not destroy it, and it is only valid while
    /// this window lives.
    pub fn handle(&self) -> *mut c_void {
        self.handle
    }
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

impl Drop for Window {
    fn drop(&mut self) {
        teardown_window(self.handle, self.id);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod tests {
    use super::*;

    #[cfg(all(test, target_os = "linux"))]
    mod gtk {
        // Dropping a window the platform has already destroyed must be harmless.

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
        // Closing one window must not take the whole application with it.

        use std::os::raw::c_int;
        use std::ptr::null_mut;
        use std::sync::PoisonError;
        use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

        unsafe extern "C" {
            fn gtk_main_level() -> c_uint;
            fn g_idle_add(
                function: extern "C" fn(*mut c_void) -> c_int,
                data: *mut c_void,
            ) -> c_uint;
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

    #[cfg(all(test, windows))]
    mod win32 {
        // A window the platform closed is not destroyed again by its drop, and a window that is not
        // the one a drop was made for is never destroyed by it.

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
            while unsafe { IsWindow(closed_handle) } != 0
                && start.elapsed() < Duration::from_secs(5)
            {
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
        // Closing one window must not take the whole application with it.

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
            fn PeekMessageA(
                msg: *mut Msg,
                hwnd: *mut c_void,
                min: u32,
                max: u32,
                remove: u32,
            ) -> i32;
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
}
