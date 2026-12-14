//! Reaching the UI thread from somewhere else.

use super::{Window, WindowId};
use crate::dispatch::{put_front, run_each};
use aurea_runtime::FrameScheduler;
use std::cell::Cell;
use std::collections::HashMap;
use std::error::Error;
use std::fmt::{Display, Formatter, Result as FmtResult};
use std::mem::take;
use std::ptr;
use std::sync::PoisonError;
use std::sync::{LazyLock, Mutex};

type QueuedCall = Box<dyn FnOnce(&Window) + Send>;

static PENDING: LazyLock<Mutex<HashMap<WindowId, Vec<QueuedCall>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

thread_local! {
    /// The window inside [`Window::run`], whose queue the native loop's frames drain.
    static RUNNING: Cell<*const Window> = const { Cell::new(ptr::null()) };
}

/// Marks `window` as the one in [`Window::run`] until dropped, a panic included.
pub(super) struct Running(*const Window);

impl Running {
    pub(super) fn new(window: &Window) -> Self {
        Self(RUNNING.replace(window))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.set(self.0);
    }
}

/// Runs the queued calls of the window in [`Window::run`], if one is.
pub(crate) fn drain_running() {
    let window = RUNNING.get();
    // SAFETY: set only while `Window::run` borrows the window, and cleared when it returns
    if let Some(window) = unsafe { window.as_ref() } {
        drain_for(window);
    }
}

/// A `Send + Sync` handle to a window, for use off the UI thread.
///
/// ```rust,no_run
/// use aurea::Window;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let window = Window::new("App", 800, 600)?;
/// let proxy = window.proxy();
///
/// std::thread::spawn(move || {
///     // Runs on the UI thread, next time the window pumps.
///     proxy.dispatch(|window| {
///         let _ = window.set_title("done");
///     });
/// });
///
/// window.run()?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowProxy {
    id: WindowId,
}

impl WindowProxy {
    pub(crate) fn new(id: WindowId) -> Self {
        Self { id }
    }

    /// Queues `call` to run on the UI thread with the window it came from, the next time that
    /// window pumps. Gives [`WindowClosed`] once the window is gone.
    ///
    /// Under [`Window::run`] only the running window pumps; a call for another window waits
    /// until that one is polled. Use [`crate::on_ui_thread`] for work that must run regardless.
    pub fn dispatch<F>(&self, call: F) -> Result<(), WindowClosed>
    where
        F: FnOnce(&Window) + Send + 'static,
    {
        {
            let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(queue) = pending.get_mut(&self.id) else {
                return Err(WindowClosed);
            };
            queue.push(Box::new(call));
        }

        FrameScheduler::wake();
        Ok(())
    }

    /// Wakes a `wait_events` or run loop without queuing a call. Queued calls stay queued.
    pub fn wake(&self) {
        FrameScheduler::wake();
    }

    /// How many calls are queued and not yet run.
    pub fn pending(&self) -> usize {
        PENDING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.id)
            .map_or(0, Vec::len)
    }
}

pub(super) fn drain_for(window: &Window) {
    let calls = {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        match pending.get_mut(&window.proxy_id()) {
            Some(queue) if !queue.is_empty() => take(queue),
            _ => return,
        }
    };

    run_each(
        calls,
        |call| call(window),
        |rest| {
            let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
            put_front(pending.entry(window.proxy_id()).or_default(), rest);
        },
    );
}

/// Whether the window in [`Window::run`] has calls waiting.
pub(crate) fn running_queued() -> bool {
    let window = RUNNING.get();
    // SAFETY: as in `drain_running`
    unsafe { window.as_ref() }.is_some_and(|window| {
        PENDING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&window.proxy_id())
            .is_some_and(|queue| !queue.is_empty())
    })
}

pub(super) fn clear_for(id: WindowId) {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&id);
}

pub(super) fn register(id: WindowId) {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(id)
        .or_default();
}

/// Returned by [`WindowProxy::dispatch`] when the window is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowClosed;

impl Display for WindowClosed {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str("the window this proxy refers to has closed")
    }
}

impl Error for WindowClosed {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AureaResult;
    use std::os::raw::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    fn live_proxy() -> WindowProxy {
        let id = fresh_id();
        register(id);
        WindowProxy::new(id)
    }

    fn fresh_id() -> WindowId {
        static NEXT: AtomicUsize = AtomicUsize::new(0x5000);
        let handle = NEXT.fetch_add(0x10, Ordering::Relaxed) as *mut c_void;
        WindowId::claim(handle)
    }

    #[test]
    fn dispatch_after_the_window_closed_is_refused_and_keeps_nothing() {
        let proxy = live_proxy();
        clear_for(proxy.id);

        let outcome = proxy.dispatch(|_| {});

        assert_eq!(outcome, Err(WindowClosed));
        assert_eq!(proxy.pending(), 0, "a closed window must retain no work");
    }

    #[test]
    fn dispatch_queues_work_without_running_it() {
        let proxy = live_proxy();
        let ran = Arc::new(AtomicUsize::new(0));
        let ran_clone = Arc::clone(&ran);

        proxy
            .dispatch(move |_| {
                ran_clone.fetch_add(1, Ordering::Relaxed);
            })
            .expect("the window is live");

        assert_eq!(proxy.pending(), 1, "work should be queued");
        assert_eq!(ran.load(Ordering::Relaxed), 0, "and not yet run");
        clear_for(proxy.id);
    }

    #[test]
    fn wake_queues_nothing_and_runs_nothing() {
        let proxy = live_proxy();
        proxy.wake();
        assert_eq!(proxy.pending(), 0);

        let ran = Arc::new(AtomicUsize::new(0));
        let ran_clone = Arc::clone(&ran);
        proxy
            .dispatch(move |_| {
                ran_clone.fetch_add(1, Ordering::Relaxed);
            })
            .expect("the window is live");
        proxy.wake();

        assert_eq!(proxy.pending(), 1, "the queued call waits for the pump");
        assert_eq!(ran.load(Ordering::Relaxed), 0);
        clear_for(proxy.id);
    }

    #[test]
    fn clear_discards_queued_work() {
        let proxy = live_proxy();
        proxy.dispatch(|_| {}).expect("the window is live");
        assert_eq!(proxy.pending(), 1);

        clear_for(proxy.id);

        assert_eq!(proxy.pending(), 0);
    }

    #[test]
    fn dispatch_from_another_thread_reaches_the_queue() {
        let proxy = live_proxy();
        let id = proxy.id;
        let handle = thread::spawn(move || proxy.dispatch(|_| {}));
        handle
            .join()
            .expect("dispatching thread panicked")
            .expect("the window is live");

        assert_eq!(WindowProxy::new(id).pending(), 1);
        clear_for(id);
    }

    #[test]
    fn ids_are_not_reused() {
        let first = fresh_id();
        let second = fresh_id();
        assert_ne!(first, second);

        register(second);
        let stale = WindowProxy::new(first);
        clear_for(first);

        assert_eq!(stale.dispatch(|_| {}), Err(WindowClosed));
        assert_eq!(WindowProxy::new(second).pending(), 0);
        clear_for(second);
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_call_dispatched_under_run_runs() -> AureaResult<()> {
        let window = Window::new("dispatch under run", 200, 100)?;
        let ran = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&ran);
        window
            .proxy()
            .dispatch(move |window| {
                seen.fetch_add(1, Ordering::Relaxed);
                window.close();
            })
            .expect("live");
        window.show();
        window.run()?;
        assert_eq!(ran.load(Ordering::Relaxed), 1);
        Ok(())
    }
}
