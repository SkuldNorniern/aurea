//! Events going in and out of a window: callbacks, polling and waiting.

use super::{Window, WindowEvent, WindowId, WindowProxy, lifecycle, proxy};
use crate::dispatch;
use crate::ffi::*;
use crate::lifecycle::{LifecycleEvent, subscribe_lifecycle_callback};
use crate::platform::ui_thread;
use crate::registry::window::{
    dispatch_farewells, dispatch_window_events, process_all_window_events, pump_for_reader,
    register_event_callback, register_update_callback, run_without_reader, take_events,
    take_unread,
};
use crate::{AureaError, AureaResult};
use std::{os::raw::c_longlong, rc::Rc, time::Duration};

impl Window {
    /// A `Send + Sync` handle for reaching this window from another thread.
    pub fn proxy(&self) -> WindowProxy {
        WindowProxy::new(self.id)
    }

    /// Runs the platform event loop until the last window closes. Every window's events and
    /// canvas frames are handled on the way, those of windows opened meanwhile too; hand such a
    /// window to [`Self::keep_open`]. Call it on the UI thread, once the window is set up and
    /// shown.
    ///
    /// # Errors
    ///
    /// [`AureaError::EventLoopError`] if the platform loop fails.
    ///
    /// ```rust,no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", (800, 600))?;
    /// window.show();
    /// window.run()
    /// # }
    /// ```
    pub fn run(&self) -> AureaResult<()> {
        ui_thread::check("Window::run");
        let _running = proxy::Running::new(self);
        let result = run_without_reader(|| {
            let result = unsafe { ng_platform_run() };
            // the loop ends with the last window, before a frame that would tell of its close
            process_all_window_events();
            proxy::release_closed();
            result
        });
        if result != 0 {
            return Err(AureaError::EventLoopError);
        }
        Ok(())
    }

    /// Keeps a second window until it closes, for one opened while another is in [`Self::run`]:
    /// nothing else has to hold it. Calls to its [`proxy`](Self::proxy) run as the first one's do.
    /// Keep a clone of the `Rc`, or a proxy, to reach it later. Call it on the UI thread.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    /// use aurea::elements::Label;
    /// use std::rc::Rc;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Presenter", (800, 600))?;
    /// window.show();
    /// aurea::task::after_frame(|| {
    ///     if let Ok(mut show) = Window::new("Show", (1280, 720)) {
    ///         let _ = Label::new("slide 1").and_then(|label| show.set_content(label));
    ///         show.show();
    ///         Rc::new(show).keep_open();
    ///     }
    /// });
    /// window.run()
    /// # }
    /// ```
    pub fn keep_open(self: Rc<Self>) {
        ui_thread::check("Window::keep_open");
        proxy::keep(self);
    }

    /// Runs `callback` with this window's id on each frame pass, under [`Self::run`] and from
    /// [`Self::process_frames`]. It runs on the UI thread, so it may hold `Rc`s.
    pub fn on_update<F>(&self, callback: F)
    where
        F: Fn(WindowId) + 'static,
    {
        register_update_callback(self.handle, callback);
    }

    /// Adds a listener for this window's lifecycle events. It runs on the UI thread, so it may
    /// hold `Rc`s; an `Rc` of this window in it keeps the window alive.
    ///
    /// ```rust,no_run
    /// use aurea::lifecycle::LifecycleEvent;
    /// use std::{cell::Cell, rc::Rc};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", (800, 600))?;
    /// let minimized = Rc::new(Cell::new(false));
    /// let seen = Rc::clone(&minimized);
    /// window.on_lifecycle_event(move |event| {
    ///     if event == LifecycleEvent::WindowMinimized {
    ///         seen.set(true);
    ///     }
    /// });
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_lifecycle_event<F>(&self, callback: F)
    where
        F: Fn(LifecycleEvent) + 'static,
    {
        let window_handle = self.handle;
        subscribe_lifecycle_callback(window_handle, lifecycle::on_ui(Rc::new(callback)));

        unsafe {
            ng_platform_window_set_lifecycle_callback(window_handle);
        }
    }

    /// Handles what the platform has waiting, without blocking, and returns this window's events.
    /// The [`Self::on_event`] listeners run before it returns.
    ///
    /// ```rust,no_run
    /// use aurea::{Window, WindowEvent};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.show();
    /// 'run: loop {
    ///     for event in window.poll_events() {
    ///         if matches!(event, WindowEvent::CloseRequested) {
    ///             break 'run;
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

    /// Waits until something happens, then hands back this window's events, for an app that runs
    /// its own loop instead of [`Self::run`]. A [`WindowProxy`] from another thread ends the wait.
    /// `timeout` of `None` waits without a limit. A timeout too long for the platform is capped.
    ///
    /// ```rust,no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", (800, 600))?;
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
        // up to the next microsecond: a short wait stays a wait
        let timeout_us = timeout.map_or(-1, |t| {
            c_longlong::try_from(t.as_nanos().div_ceil(1000)).unwrap_or(c_longlong::MAX)
        });
        pump_for_reader(|| unsafe {
            ng_platform_wait_events(timeout_us);
        });
        self.drain_events()
    }

    /// Runs calls posted to this window and queued UI-thread work.
    pub(super) fn drain_shared(&self) {
        proxy::drain_for(self);
        dispatch::drain();
    }

    /// Adds a listener for this window's events. Listeners run in the order added, under
    /// [`Self::run`] and on [`Self::poll_events`] or [`Self::wait_events`].
    ///
    /// ```rust,no_run
    /// use aurea::{Window, WindowEvent};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.on_event(|event| {
    ///     if let WindowEvent::Resized { width, height, .. } = event {
    ///         println!("resized to {width}x{height}");
    ///     }
    /// });
    /// window.show();
    /// window.run()
    /// # }
    /// ```
    pub fn on_event<F>(&self, callback: F)
    where
        F: Fn(&WindowEvent) + 'static,
    {
        ui_thread::check("Window::on_event");
        register_event_callback(self.handle, Rc::new(callback));
    }
}

pub(super) fn pump_platform_events() {
    pump_for_reader(|| unsafe {
        ng_platform_poll_events();
    });
}

impl Window {
    pub(super) fn proxy_id(&self) -> WindowId {
        self.id
    }

    pub(super) fn drain_events(&self) -> Vec<WindowEvent> {
        self.drain_shared();
        dispatch_farewells();

        let mut events = take_unread(self.handle);
        let queued = take_events(self.handle, &self.event_queue);
        dispatch_window_events(self.handle, &queued);
        events.extend(queued);
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::window::unregister_event_callbacks;
    use std::cell::RefCell;
    use std::os::raw::c_void;

    // libtest is off the main thread, which Apple needs
    #[cfg(not(target_vendor = "apple"))]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_waiting_close_is_not_asked_again_until_it_is_answered() -> AureaResult<()> {
        use crate::window::CloseAnswer;

        let window = Window::new("test", (200, 100))?;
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

    #[cfg(all(test, windows))]
    mod win32 {
        use crate::window::ScrollEvent;
        use crate::{AureaResult, Window, WindowEvent};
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
            let window = Window::new("wheel", (300, 200))?;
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
}
