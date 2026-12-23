//! Work handed to the UI thread from any other thread, without a window, and work the UI thread
//! puts off until the frame it is in has finished.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::mem::forget;
use std::sync::PoisonError;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use aurea_runtime::FrameScheduler;

#[cfg(target_os = "android")]
use crate::android;
#[cfg(target_os = "ios")]
use crate::ios;
use crate::platform::ui_thread;
use crate::render::{CanvasId, request_canvas_redraw};
use crate::task;

type Call = Box<dyn FnOnce() + Send>;
type LocalCall = Box<dyn FnOnce()>;

static QUEUE: Mutex<VecDeque<Call>> = Mutex::new(VecDeque::new());

thread_local! {
    static LATER: RefCell<VecDeque<LocalCall>> = const { RefCell::new(VecDeque::new()) };
}

/// Queues `call` to run on the UI thread, soon, whether a window is shown or not. It takes a
/// closure because that is how work moves to another thread.
///
/// ```rust,no_run
/// std::thread::spawn(|| {
///     aurea::task::on_ui_thread(|| println!("on the UI thread"));
/// });
/// ```
pub fn on_ui_thread(call: impl FnOnce() + Send + 'static) {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(Box::new(call));
    wake_host();
}

/// Runs `call` on the UI thread after `delay`, from any thread, and wakes it. It cannot be
/// cancelled. On the UI thread, a spawned [`sleep`](crate::task::sleep) read with
/// [`try_take`](crate::task::Task::try_take) does the same without one.
///
/// ```rust,no_run
/// use std::time::Duration;
///
/// aurea::task::run_after(Duration::from_secs(2), || println!("two seconds later"));
/// ```
pub fn run_after(delay: Duration, call: impl FnOnce() + Send + 'static) {
    thread::spawn(move || {
        thread::sleep(delay);
        on_ui_thread(call);
    });
}

/// Runs `call` on the UI thread once the frame being drawn has finished, with nothing borrowed: not
/// the canvas, not the renderer, not the state a draw callback holds. An
/// [`App`](crate::app::App) has [`after_frame`](crate::app::App::after_frame) for this.
///
/// ```rust,no_run
/// # use std::{cell::RefCell, rc::Rc};
/// # let app = Rc::new(RefCell::new(Vec::<std::path::PathBuf>::new()));
/// # let window = Rc::new(aurea::Window::new("App", (400, 300)).unwrap());
/// // In a draw callback, when an "Open" button was clicked:
/// let (app, window) = (Rc::clone(&app), Rc::clone(&window));
/// aurea::task::after_frame(move || {
///     if let Ok(paths) = aurea::dialog::FileDialog::new().open(&window) {
///         app.borrow_mut().extend(paths);
///     }
/// });
/// ```
pub fn after_frame(call: impl FnOnce() + 'static) {
    if !ui_thread::allowed("after_frame") {
        return;
    }
    LATER.with(|later| later.borrow_mut().push_back(Box::new(call)));
    wake_host();
}

/// Wakes the UI thread from any thread, for a worker that has something new to draw. The frame
/// comes from the desktop loop, or the mobile host's next frame. Copy it into each worker.
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// use aurea::render::{Canvas, RendererBackend};
///
/// let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
/// let wake = aurea::task::wake_canvas(canvas.id());
/// std::thread::spawn(move || {
///     // Change the shared data, then ask for a frame.
///     wake.wake();
/// });
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct WakeHandle {
    canvas: Option<CanvasId>,
}

impl WakeHandle {
    /// Asks for a frame, and a redraw of the canvas it was made for.
    pub fn wake(self) {
        if let Some(id) = self.canvas {
            request_canvas_redraw(id);
        }
        wake_host();
    }
}

/// A [`WakeHandle`] for a worker started before its canvas exists: it wakes the UI until
/// [`Self::set_canvas`], and redraws the canvas too from then on. Clones share the canvas.
#[derive(Clone, Debug, Default)]
pub struct LateWakeHandle {
    canvas: Arc<OnceLock<CanvasId>>,
}

impl LateWakeHandle {
    /// A handle with no canvas yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Names the canvas, once; a later call changes nothing.
    pub fn set_canvas(&self, id: CanvasId) {
        let _ = self.canvas.set(id);
    }

    /// Asks for a frame, and a redraw of the canvas when it has one.
    pub fn wake(&self) {
        WakeHandle {
            canvas: self.canvas.get().copied(),
        }
        .wake();
    }
}

/// A handle a worker can keep, on every host.
pub fn wake_handle() -> WakeHandle {
    WakeHandle::default()
}

/// A handle that also redraws `id` when woken, on every host.
pub fn wake_canvas(id: CanvasId) -> WakeHandle {
    WakeHandle { canvas: Some(id) }
}

pub(crate) fn wake_host() {
    FrameScheduler::wake();
    #[cfg(target_os = "ios")]
    ios::request_frame();
    #[cfg(target_os = "android")]
    android::request_frame();
}

pub(crate) fn drain() {
    let queue = || QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    let count = queue().len();
    run_queued(count, || queue().pop_front(), |call| call());
    let count = LATER.with(|later| later.borrow().len());
    let next = || LATER.with(|later| later.borrow_mut().pop_front());
    run_queued(count, next, |call| call());
    task::run_ready();
}

/// Whether calls wait for the next drain.
pub(crate) fn queued() -> bool {
    !QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
        || LATER.with(|later| !later.borrow().is_empty())
        || task::ready()
}

/// Runs the calls `next` gives, `count` at most, so one queued meanwhile waits a turn. Each is
/// taken only when its turn comes: a call may run a loop of its own, as a dialog does, and that
/// loop gets on with the rest. When one panics the rest stay queued and a frame is asked for.
pub(crate) fn run_queued<C>(
    count: usize,
    mut next: impl FnMut() -> Option<C>,
    mut run: impl FnMut(C),
) {
    struct WakeOnPanic;
    impl Drop for WakeOnPanic {
        fn drop(&mut self) {
            wake_host();
        }
    }
    let wake = WakeOnPanic;
    for _ in 0..count {
        let Some(call) = next() else { break };
        run(call);
    }
    forget(wake);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::catch_unwind;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_QUEUE: Mutex<()> = Mutex::new(());

    #[test]
    fn queued_calls_run_once_in_order_and_may_queue_more() {
        let _serial = TEST_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let runs = Arc::new(AtomicUsize::new(0));
        for n in 0..3 {
            let seen = seen.clone();
            let runs = runs.clone();
            on_ui_thread(move || {
                runs.fetch_add(1, Ordering::SeqCst);
                seen.lock().unwrap_or_else(PoisonError::into_inner).push(n);
                if n == 2 {
                    let seen = seen.clone();
                    on_ui_thread(move || {
                        seen.lock().unwrap_or_else(PoisonError::into_inner).push(9)
                    });
                }
            });
        }
        drain();
        assert_eq!(
            *seen.lock().unwrap_or_else(PoisonError::into_inner),
            [0, 1, 2]
        );
        drain();
        assert_eq!(
            *seen.lock().unwrap_or_else(PoisonError::into_inner),
            [0, 1, 2, 9]
        );
        drain();
        assert_eq!(runs.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_call_that_panics_loses_only_itself() {
        let _serial = TEST_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = Arc::new(Mutex::new(Vec::new()));
        for n in 0..3 {
            let seen = seen.clone();
            on_ui_thread(move || {
                assert_ne!(n, 1, "the one that panics");
                seen.lock().unwrap_or_else(PoisonError::into_inner).push(n);
            });
        }
        let later = Arc::clone(&seen);
        LATER.with(|queue| {
            queue.borrow_mut().push_back(Box::new(move || {
                later.lock().unwrap_or_else(PoisonError::into_inner).push(7)
            }))
        });
        assert!(catch_unwind(drain).is_err());
        assert!(queued());
        drain();
        assert_eq!(
            *seen.lock().unwrap_or_else(PoisonError::into_inner),
            [0, 2, 7]
        );
        assert!(!queued());
    }

    #[test]
    fn put_off_calls_run_at_the_next_drain_and_may_hold_rc() {
        let _serial = TEST_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        use std::rc::Rc;
        let seen = Rc::new(RefCell::new(Vec::new()));
        let held = Rc::clone(&seen);
        LATER.with(|later| {
            later.borrow_mut().push_back(Box::new(move || {
                held.borrow_mut().push(1);
                let again = Rc::clone(&held);
                LATER.with(|later| {
                    later
                        .borrow_mut()
                        .push_back(Box::new(move || again.borrow_mut().push(2)))
                });
            }));
        });
        assert!(seen.borrow().is_empty(), "not before the frame ends");
        drain();
        assert_eq!(*seen.borrow(), [1]);
        drain();
        assert_eq!(
            *seen.borrow(),
            [1, 2],
            "one queued while running waits a turn"
        );
    }

    #[test]
    fn a_call_that_runs_a_loop_of_its_own_lets_the_rest_go_on() {
        let _serial = TEST_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        let runs = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&runs);
        on_ui_thread(move || {
            drain();
            assert_eq!(seen.load(Ordering::SeqCst), 1, "the next call ran in here");
        });
        let next = Arc::clone(&runs);
        on_ui_thread(move || {
            next.fetch_add(1, Ordering::SeqCst);
        });
        drain();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(!queued());
    }
}
