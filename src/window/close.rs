//! The close flags a window shares between its methods and its lifecycle listener.

use super::{CloseAnswer, Window, WindowEvent, native};
use crate::ffi::*;
use crate::platform::ui_thread;
use crate::{AureaError, AureaResult};
use aurea_runtime::{EventQueue, FrameScheduler};
use std::collections::HashMap;
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// The close flags of each open window by handle, so a quit closes them all.
static OPEN: Mutex<Option<HashMap<usize, Weak<CloseFlags>>>> = Mutex::new(None);

/// Notes an open window, for [`close_all`].
pub(super) fn opened(handle: *mut c_void, flags: &Arc<CloseFlags>) {
    OPEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default()
        .insert(handle as usize, Arc::downgrade(flags));
}

/// Whether the window with `handle` and `flags` is still on the platform's side.
pub(super) fn is_open(handle: *mut c_void, flags: &Arc<CloseFlags>) -> bool {
    OPEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|open| open.get(&(handle as usize)))
        .is_some_and(|kept| ptr::eq(kept.as_ptr(), Arc::as_ptr(flags)))
        && !flags.gone.load(Ordering::Acquire)
}

/// Notes that the platform closed the window.
pub(crate) fn mark_closed(handle: *mut c_void) {
    let flags = OPEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|open| open.get(&(handle as usize)))
        .and_then(Weak::upgrade);
    if let Some(flags) = flags {
        flags.gone.store(true, Ordering::Release);
        FrameScheduler::wake();
    }
}

/// The event queues of the sheets over each window, by the owner's handle.
static SHEETS: Mutex<Option<HashMap<usize, Vec<Weak<EventQueue>>>>> = Mutex::new(None);

/// Notes that the sheet with `queue` is over `owner`, so it hears when the owner is closed.
pub(super) fn sheet_over(owner: *mut c_void, queue: &Arc<EventQueue>) {
    let mut sheets = SHEETS.lock().unwrap_or_else(PoisonError::into_inner);
    let list = sheets
        .get_or_insert_default()
        .entry(owner as usize)
        .or_default();
    list.retain(|sheet| sheet.strong_count() > 0);
    list.push(Arc::downgrade(queue));
}

/// Tells the sheets over `owner`, which the platform takes away with it, that they are closed.
pub(super) fn close_sheets(owner: *mut c_void) {
    let sheets = SHEETS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|sheets| sheets.remove(&(owner as usize)))
        .unwrap_or_default();
    for queue in sheets.iter().filter_map(Weak::upgrade) {
        queue.push(WindowEvent::Closed);
    }
    if !sheets.is_empty() {
        FrameScheduler::wake();
    }
}

/// Forgets a window the platform destroyed.
pub(super) fn forgot(handle: *mut c_void) {
    if let Some(sheets) = SHEETS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        sheets.remove(&(handle as usize));
    }
    if let Some(open) = OPEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        open.remove(&(handle as usize));
    }
}

/// Closes every open window past its guard, as [`Window::close`] does, for a quit.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) fn close_all() {
    let open: Vec<(usize, Arc<CloseFlags>)> = OPEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .flatten()
        .filter_map(|(&handle, flags)| Some((handle, flags.upgrade()?)))
        .collect();
    for (handle, flags) in open {
        // closing one may drop another: skip a window gone since, or a new one at its handle
        let still = OPEN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|open| open.get(&handle))
            .is_some_and(|kept| ptr::eq(kept.as_ptr(), Arc::as_ptr(&flags)));
        if still {
            native::force_close(handle as *mut c_void, &flags);
        }
    }
}

#[derive(Default)]
pub(super) struct CloseFlags {
    forced: AtomicBool,
    waiting: AtomicBool,
    /// The platform closed the window, whose object may live on until it is dropped.
    gone: AtomicBool,
}

impl CloseFlags {
    pub(super) fn shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Marks the next will-close as one the window asked for, so it is not a request.
    pub(super) fn mark_forced(&self) {
        self.forced.store(true, Ordering::Release);
    }

    /// Consumes the forced mark: true when the will-close is the window's own.
    pub(super) fn take_forced(&self) -> bool {
        self.forced.swap(false, Ordering::AcqRel)
    }

    pub(super) fn is_waiting(&self) -> bool {
        self.waiting.load(Ordering::Acquire)
    }

    pub(super) fn set_waiting(&self, waiting: bool) {
        self.waiting.store(waiting, Ordering::Release);
    }

    #[cfg(all(test, not(target_vendor = "apple")))]
    pub(super) fn is_forced(&self) -> bool {
        self.forced.load(Ordering::Acquire)
    }
}

impl Window {
    /// Asks the window to close, as its close button does. An answer from
    /// [`Self::on_close_request`] still applies. To close past a guard, use [`Self::close`].
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.request_close();
    /// # Ok(())
    /// # }
    /// ```
    pub fn request_close(&self) {
        unsafe {
            ng_platform_window_request_close(self.handle);
        }
    }

    /// Makes closing the window hide it instead of destroying it. Windows, macOS and Linux only;
    /// elsewhere this returns [`AureaError::Unsupported`].
    pub fn set_hide_on_close(&self, hide: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_hide_on_close");
        if !cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            return Err(AureaError::unsupported("hide_on_close"));
        }
        let result = unsafe { ng_platform_window_set_hide_on_close(self.handle, i32::from(hide)) };
        if result != 0 {
            return Err(AureaError::PlatformError(result));
        }
        Ok(())
    }

    /// Keeps the window open when the person asks it to close, until [`Self::close`] or an answer
    /// from [`Self::on_close_request`].
    ///
    /// # Errors
    ///
    /// [`AureaError::Unsupported`] except on Windows, macOS and Linux.
    pub fn set_close_guard(&self, guarded: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_close_guard");
        if !cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            return Err(AureaError::unsupported("set_close_guard"));
        }
        native::set_close_guard(self.handle, guarded);
        Ok(())
    }

    /// Asks `answer` when the person closes the window: a [`CloseAnswer`], or true to close it and
    /// false to keep it. With [`CloseAnswer::Wait`], for a question or a save still running, it is
    /// not asked again until [`Self::answer_close`], which a worker reaches through a
    /// [`WindowProxy`](crate::window::WindowProxy).
    ///
    /// ```no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// use aurea::window::{CloseAnswer, Window};
    /// let window = Window::new("Editor", (800, 600))?;
    /// window.on_close_request(|| {
    ///     // start the save here; when it is done, call answer_close(saved)
    ///     CloseAnswer::Wait
    /// });
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_close_request<A: Into<CloseAnswer>>(&self, answer: impl Fn() -> A + 'static) {
        // only the desktops ask to close, so elsewhere there is nothing to guard
        let _ = self.set_close_guard(true);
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

    /// Answers a close that is waiting. [`CloseAnswer::Close`], or true, closes the window.
    /// [`CloseAnswer::Keep`], or false, keeps it, as for a save that failed, and the next close
    /// asks again. [`CloseAnswer::Wait`] leaves it waiting: close requests are not asked about
    /// until a later answer.
    pub fn answer_close(&self, answer: impl Into<CloseAnswer>) {
        ui_thread::check("Window::answer_close");
        let answer = answer.into();
        self.close_flags.set_waiting(answer == CloseAnswer::Wait);
        if answer == CloseAnswer::Close {
            self.close();
        }
    }

    /// Closes the window, even while it is guarded.
    pub fn close(&self) {
        ui_thread::check("Window::close");
        native::force_close(self.handle, &self.close_flags);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_over_a_closed_window_hear_closed_once() {
        let (owner, other) = (0x51_0000 as *mut c_void, 0x52_0000 as *mut c_void);
        let (sheet, stranger) = (Arc::new(EventQueue::new()), Arc::new(EventQueue::new()));
        sheet_over(owner, &sheet);
        sheet_over(other, &stranger);
        close_sheets(owner);
        close_sheets(owner);
        let heard = sheet.pop_all();
        assert!(matches!(heard[..], [WindowEvent::Closed]), "{heard:?}");
        assert!(stranger.pop_all().is_empty());
        close_sheets(other);
    }

    #[cfg(all(test, target_os = "linux"))]
    mod gtk {
        // Closing a hide-on-close window hides it and keeps it; without the flag it closes.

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
            let window = Window::new("hide", (200, 150))?;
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
            let window = Window::new("close", (200, 150))?;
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
            let window = Window::new("closed", (200, 150))?;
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
}
