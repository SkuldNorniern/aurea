//! Turns the platform's lifecycle notices into window events.

use super::close::{self, CloseFlags};
use super::{native, run_state};
use crate::dispatch::on_ui_thread;
use crate::lifecycle::{LifecycleCallback, LifecycleEvent};
use crate::platform::trim_memory;
use crate::render::{redraw_canvases_in, release_frames_in};
use aurea_foundation::WindowEvent;
use aurea_runtime::{EventQueue, FrameScheduler};
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::raw::c_void;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, ThreadId};

type AppListener = Rc<dyn Fn(LifecycleEvent)>;

thread_local! {
    /// The app's listeners, kept on the thread that added them so they need not be `Send`.
    static APP_LISTENERS: RefCell<HashMap<u64, AppListener>> = RefCell::new(HashMap::new());
}

/// Takes the app's listener out when the registry drops its stand-in.
struct Entry {
    key: u64,
    owner: ThreadId,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if thread::current().id() != self.owner {
            return;
        }
        // dropped after the borrow: a listener may own a window, whose drop comes back here
        let removed = APP_LISTENERS
            .try_with(|all| all.borrow_mut().remove(&self.key))
            .ok()
            .flatten();
        drop(removed);
    }
}

fn run_app_listener(key: u64, event: LifecycleEvent) {
    let found = APP_LISTENERS.try_with(|all| all.borrow().get(&key).cloned());
    if let Ok(Some(listener)) = found {
        listener(event);
    }
}

/// A `Send + Sync` stand-in for `listener` in the shared lifecycle registry. Called on another
/// thread, it posts the event to the thread that owns the listener, the UI thread.
pub(super) fn on_ui(listener: AppListener) -> LifecycleCallback {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let entry = Entry {
        key: NEXT.fetch_add(1, Ordering::Relaxed),
        owner: thread::current().id(),
    };
    APP_LISTENERS.with(|all| all.borrow_mut().insert(entry.key, listener));
    Arc::new(move |event| {
        // the whole guard, not only its `Copy` fields, or it drops here and takes the listener
        let entry = &entry;
        let key = entry.key;
        if thread::current().id() == entry.owner {
            run_app_listener(key, event);
        } else {
            on_ui_thread(move || run_app_listener(key, event));
        }
    })
}

/// The listener a window registers for its own lifecycle: converts each notice and queues it.
pub(super) fn listener(
    handle: *mut c_void,
    queue: Arc<EventQueue>,
    close: Arc<CloseFlags>,
) -> LifecycleCallback {
    // Raw pointers are not Send; the handle is only used on the UI thread.
    let handle = handle as usize;
    Arc::new(move |event| {
        if let Some(event) = convert(handle as *mut c_void, &close, event) {
            queue.push(event);
            FrameScheduler::wake();
        }
    })
}

fn convert(handle: *mut c_void, close: &CloseFlags, event: LifecycleEvent) -> Option<WindowEvent> {
    Some(match event {
        LifecycleEvent::WindowWillClose => {
            if close.take_forced() {
                close::close_sheets(handle);
                WindowEvent::Closed
            } else {
                WindowEvent::CloseRequested
            }
        }
        LifecycleEvent::WindowMoved => {
            run_state::moved(handle);
            let (x, y) = native::position(handle);
            WindowEvent::Moved { x, y }
        }
        LifecycleEvent::WindowResized => {
            run_state::moved(handle);
            let (width, height) = native::size(handle);
            let (width, height) = (width.cast_unsigned(), height.cast_unsigned());
            let scale = native::scale(handle);
            WindowEvent::Resized {
                width,
                height,
                scale,
                canvas_width: native::canvas_pixels(width, scale),
                canvas_height: native::canvas_pixels(height, scale),
            }
        }
        LifecycleEvent::WindowMinimized => {
            release_frames_in(handle);
            WindowEvent::Minimized
        }
        LifecycleEvent::WindowRestored => {
            redraw_canvases_in(handle);
            WindowEvent::Restored
        }
        LifecycleEvent::MemoryWarning => {
            trim_memory();
            WindowEvent::MemoryWarning
        }
        LifecycleEvent::WindowFullscreenChanged => {
            WindowEvent::FullscreenChanged(super::monitor::is_fullscreen(handle))
        }
        LifecycleEvent::MonitorsChanged => WindowEvent::MonitorsChanged,
        LifecycleEvent::Occlusion(level) => WindowEvent::OcclusionChanged(level),
        LifecycleEvent::SurfaceLost => WindowEvent::SurfaceLost,
        LifecycleEvent::SurfaceRecreated => WindowEvent::SurfaceRecreated,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::native::canvas_pixels;
    use super::*;
    use crate::lifecycle::{
        invoke_lifecycle_callback, subscribe_lifecycle_callback, unregister_lifecycle_callback,
    };
    use std::cell::Cell;

    #[test]
    fn an_app_listener_may_hold_rc_state_and_goes_with_its_window() {
        let window = 0x2001 as *mut c_void;
        let calls = Rc::new(Cell::new(0));
        let seen = Rc::clone(&calls);
        let listener = Rc::new(move |_| seen.set(seen.get() + 1));
        subscribe_lifecycle_callback(window, on_ui(listener));

        invoke_lifecycle_callback(window, LifecycleEvent::WindowRestored);
        assert_eq!(calls.get(), 1);

        unregister_lifecycle_callback(window);
        assert_eq!(Rc::strong_count(&calls), 1, "the listener was not dropped");
    }

    #[test]
    fn canvas_pixels_round_like_the_canvases() {
        assert_eq!(canvas_pixels(800, 2.0), 1600);
        assert_eq!(canvas_pixels(801, 1.25), 1001);
        assert_eq!(canvas_pixels(3, 1.5), 5, "4.5 rounds up");
        assert_eq!(canvas_pixels(0, 2.0), 0);
    }
}
