//! Keeps a list of windows for an app that runs its own loop: poll their events and run their
//! frames together.

use crate::AureaResult;
use crate::window::{Window, WindowEvent, WindowId};
use aurea_foundation::opaque_debug;
use std::cell::RefCell;
use std::os::raw::c_void;
use std::rc::Rc;

/// The windows of a multi-window app that polls them itself. It holds `Rc`s, so a window stays
/// alive while listed. Under [`Window::run`] use [`Window::keep_open`] instead.
pub struct WindowManager {
    windows: RefCell<Vec<Rc<Window>>>,
}

impl WindowManager {
    /// Creates a manager with no windows.
    pub fn new() -> Self {
        Self {
            windows: RefCell::new(Vec::new()),
        }
    }

    /// Adds `window` to the list.
    pub fn register(&self, window: Rc<Window>) {
        self.windows.borrow_mut().push(window);
    }

    /// Removes the window with `id`.
    pub fn remove(&self, id: WindowId) {
        self.windows.borrow_mut().retain(|w| w.id() != id);
    }

    /// Removes the window whose [`Window::handle`] is `window_handle`.
    #[deprecated(since = "0.2.0", note = "use `remove` with `Window::id`")]
    pub fn unregister(&self, window_handle: *mut c_void) {
        self.windows
            .borrow_mut()
            .retain(|w| w.handle != window_handle);
    }

    /// The listed windows, in the order they were added.
    pub fn windows(&self) -> Vec<Rc<Window>> {
        self.windows.borrow().clone()
    }

    /// How many windows are listed.
    pub fn count(&self) -> usize {
        self.windows.borrow().len()
    }

    /// The listed window with `id`, if any.
    pub fn get(&self, id: WindowId) -> Option<Rc<Window>> {
        self.windows.borrow().iter().find(|w| w.id() == id).cloned()
    }

    /// The listed window whose [`Window::handle`] is `handle`, if any.
    #[deprecated(since = "0.2.0", note = "use `get` with `Window::id`")]
    pub fn find(&self, handle: *mut c_void) -> Option<Rc<Window>> {
        self.windows
            .borrow()
            .iter()
            .find(|w| w.handle == handle)
            .cloned()
    }

    /// Pumps the platform's events, then returns the events of every listed window, each with its
    /// [`WindowId`].
    ///
    /// ```rust,no_run
    /// use aurea::window::WindowManager;
    /// use aurea::{Window, WindowEvent};
    /// use std::rc::Rc;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let manager = WindowManager::new();
    /// manager.register(Rc::new(Window::new("Main", (800, 600))?));
    /// for (id, event) in manager.poll_all_events() {
    ///     if matches!(event, WindowEvent::CloseRequested) {
    ///         println!("window {} asked to close", id.get());
    ///     }
    /// }
    /// manager.process_all_frames()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn poll_all_events(&self) -> Vec<(WindowId, WindowEvent)> {
        super::pump_platform_events();

        let mut all_events = Vec::new();
        let windows = self.windows();
        for window in windows {
            let events = window.drain_events();
            let window_id = window.id();
            all_events.extend(events.into_iter().map(|event| (window_id, event)));
        }
        all_events
    }

    /// Runs the frames of every listed window, as [`Window::process_frames`] does for one.
    pub fn process_all_frames(&self) -> AureaResult<()> {
        let windows = self.windows();
        for window in windows {
            window.process_frames()?;
        }
        Ok(())
    }
}

impl Default for WindowManager {
    fn default() -> Self {
        Self::new()
    }
}

opaque_debug! {
    [] WindowManager, "WindowManager" { windows }
}
