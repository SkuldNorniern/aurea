//! Reaching the UI thread from somewhere else.

use super::{Window, WindowId, close};
use crate::dispatch::run_queued;
use aurea_runtime::FrameScheduler;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt::{Display, Formatter, Result as FmtResult};
use std::mem::ManuallyDrop;
use std::ptr;
use std::rc::Rc;
use std::sync::PoisonError;
use std::sync::{LazyLock, Mutex};

type QueuedCall = Box<dyn FnOnce(&Window) + Send>;

static PENDING: LazyLock<Mutex<HashMap<WindowId, VecDeque<QueuedCall>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

thread_local! {
    /// The window inside [`Window::run`], whose queue the native loop's frames drain.
    static RUNNING: Cell<*const Window> = const { Cell::new(ptr::null()) };
    /// Windows the loop holds until they close.
    /// What is left when the thread ends goes with the process: dropping a window needs the other
    /// tables.
    static KEPT: ManuallyDrop<RefCell<Vec<Rc<Window>>>> =
        const { ManuallyDrop::new(RefCell::new(Vec::new())) };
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

/// Holds `window` until it closes, see [`Window::keep_open`].
pub(super) fn keep(window: Rc<Window>) {
    KEPT.with(|kept| {
        let mut kept = kept.borrow_mut();
        if !kept.iter().any(|other| Rc::ptr_eq(other, &window)) {
            kept.push(window);
        }
    });
    FrameScheduler::wake();
}

/// Lets go of the kept windows that closed, once their last events were heard.
pub(crate) fn release_closed() {
    let closed: Vec<Rc<Window>> = KEPT.with(|kept| {
        let gone = |window: &mut Rc<Window>| {
            !close::is_open(window.handle, &window.close_flags) && window.event_queue.is_empty()
        };
        kept.borrow_mut().extract_if(.., gone).collect()
    });
    // dropped after the borrow: a window's content may hold anything
    drop(closed);
}

/// Runs the queued calls of the window in [`Window::run`], if one is, and of the kept ones.
pub(crate) fn drain_running() {
    let window = RUNNING.get();
    // SAFETY: set only while `Window::run` borrows the window, and cleared when it returns
    if let Some(window) = unsafe { window.as_ref() } {
        drain_for(window);
    }
    let kept = KEPT.with(|kept| kept.borrow().clone());
    for window in kept {
        drain_for(&window);
    }
}

/// A `Send + Sync` handle to a window, for use off the UI thread.
///
/// ```rust,no_run
/// use aurea::Window;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let window = Window::new("App", (800, 600))?;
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
    /// Under [`Window::run`] that is the running window and those given to
    /// [`Window::keep_open`]; a call for another waits until that one is polled. Use
    /// [`crate::task::on_ui_thread`] for work that must run regardless.
    pub fn dispatch<F>(&self, call: F) -> Result<(), WindowClosed>
    where
        F: FnOnce(&Window) + Send + 'static,
    {
        {
            let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(queue) = pending.get_mut(&self.id) else {
                return Err(WindowClosed);
            };
            queue.push_back(Box::new(call));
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
            .map_or(0, VecDeque::len)
    }
}

pub(super) fn drain_for(window: &Window) {
    let pending = || PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    let id = window.proxy_id();
    let count = pending().get(&id).map_or(0, VecDeque::len);
    run_queued(
        count,
        || pending().get_mut(&id)?.pop_front(),
        |call| call(window),
    );
}

/// Whether a window whose calls the loop runs has some waiting.
pub(crate) fn running_queued() -> bool {
    let pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    let waits = |window: &Window| {
        pending
            .get(&window.id)
            .is_some_and(|queue| !queue.is_empty())
    };
    // SAFETY: as in `drain_running`
    let running = unsafe { RUNNING.get().as_ref() }.is_some_and(waits);
    running || KEPT.with(|kept| kept.borrow().iter().any(|window| waits(window)))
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
#[non_exhaustive]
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
    #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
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

    #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_call_dispatched_under_run_runs() -> AureaResult<()> {
        let window = Window::new("dispatch under run", (200, 100))?;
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

    /// The presenter and the show: a window opened under `run` hears its events, draws its
    /// canvas, runs its calls and goes when it closes, and the first one goes on.
    #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
    #[test]
    #[ignore = "creates native windows; run with --ignored"]
    fn a_window_kept_open_under_run_lives_until_it_closes() -> AureaResult<()> {
        use crate::WindowEvent;
        use crate::render::{Canvas, Color, RendererBackend};
        use crate::task::{after_frame, run_after};
        use std::rc::Weak;
        use std::time::Duration;

        #[derive(Default)]
        struct Seen {
            drawn: Cell<u32>,
            resized: Cell<bool>,
            called: Cell<bool>,
            closed: Cell<bool>,
        }
        thread_local! {
            static SHOW: RefCell<Weak<Window>> = const { RefCell::new(Weak::new()) };
            static SEEN: Seen = Seen::default();
            static GONE: Cell<bool> = const { Cell::new(false) };
        }

        let first = Window::new("first", (240, 120))?;
        first.show();
        let first_proxy = first.proxy();
        after_frame(move || {
            let mut show = Window::new("second", (200, 100)).expect("second window");
            let canvas = Canvas::new((200, 100), RendererBackend::Cpu).expect("canvas");
            canvas
                .set_draw_callback(|ctx| {
                    SEEN.with(|seen| seen.drawn.set(seen.drawn.get() + 1));
                    ctx.clear(Color::rgb(20, 40, 60))
                })
                .expect("draw callback");
            show.set_content(canvas).expect("content");
            show.on_event(|event| {
                SEEN.with(|seen| match event {
                    WindowEvent::Resized { .. } => seen.resized.set(true),
                    WindowEvent::Closed => seen.closed.set(true),
                    _ => {}
                });
            });
            show.show();
            let show = Rc::new(show);
            SHOW.set(Rc::downgrade(&show));
            let proxy = show.proxy();
            show.keep_open();
            run_after(Duration::from_millis(300), move || {
                proxy
                    .dispatch(|show| {
                        SEEN.with(|seen| seen.called.set(true));
                        show.set_size((260, 140));
                    })
                    .expect("live");
            });
            run_after(Duration::from_millis(700), move || {
                proxy.dispatch(Window::close).expect("live");
            });
            run_after(Duration::from_millis(1000), move || {
                GONE.set(SHOW.with_borrow(Weak::strong_count) == 0);
                first_proxy
                    .dispatch(Window::close)
                    .expect("the first goes on");
            });
        });
        first.run()?;
        SEEN.with(|seen| {
            assert!(seen.drawn.get() > 0, "its canvas drew");
            assert!(seen.called.get(), "its call ran");
            assert!(seen.resized.get(), "it heard its events");
            assert!(seen.closed.get(), "and its close");
        });
        assert!(GONE.get(), "nothing holds it once it closed");
        Ok(())
    }
}
