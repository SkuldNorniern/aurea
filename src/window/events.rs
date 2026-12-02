//! Events going in and out of a window: callbacks, polling and waiting.

use super::{Window, WindowEvent, WindowId, WindowProxy, proxy};
use crate::dispatch;
use crate::ffi::*;
use crate::lifecycle::{LifecycleEvent, subscribe_lifecycle_callback};
use crate::platform::ui_thread;
use crate::registry::window::{
    dispatch_window_events, pump_for_reader, register_event_callback, register_update_callback,
    take_unread,
};
use crate::{AureaError, AureaResult};
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use std::ptr::null_mut;
use std::sync::PoisonError;
use std::{os::raw::c_int, rc::Rc, sync::Arc, time::Duration};

impl Window {
    /// A `Send + Sync` handle for reaching this window from another thread.
    pub fn proxy(&self) -> WindowProxy {
        WindowProxy::new(self.id)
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
    pub(super) fn drain_shared(&self) {
        proxy::drain_for(self);
        dispatch::drain();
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::window::unregister_event_callbacks;
    use crate::window::close::CloseFlags;
    use crate::window::{
        CloseAnswer, EventQueue, KeyCode, Modifiers, MouseButton, PointerKind, ScrollEvent,
    };
    use std::cell::RefCell;
    use std::os::raw::c_void;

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

    #[cfg(all(test, windows))]
    mod win32 {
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
}
