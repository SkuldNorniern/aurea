//! Requests frames and runs per-frame work: canvas redraws, frame callbacks and tickers.
//!
//! Request flags are global. Canvases, callbacks and tickers live on the thread that registers
//! them, and run when [`FrameScheduler::process_frames`] is called on that thread.

use crate::frame_clock::FrameClock;
use aurea_foundation::AureaError;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::os::raw::c_void;
use std::rc::Rc;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

type CanvasRedrawCallback = Rc<dyn Fn() -> Result<(), AureaError>>;
type FrameCallback = Rc<dyn Fn() + 'static>;
type TickerFn = Rc<RefCell<dyn FnMut(FrameInfo) -> bool>>;
type RequestFrameHook = Option<Arc<dyn Fn() + Send + Sync>>;

/// Handle for a per-frame callback. Pass it to [`FrameScheduler::unregister_frame_callback`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameCallbackId(u64);

/// Handle for a registered ticker. Pass it to [`FrameScheduler::unregister_ticker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TickerId(u64);

/// Time information passed to every ticker each frame.
///
/// ```
/// use aurea_runtime::FrameScheduler;
/// use std::cell::RefCell;
/// use std::rc::Rc;
///
/// let frames = Rc::new(RefCell::new(Vec::new()));
/// let seen = Rc::clone(&frames);
/// FrameScheduler::register_ticker(move |info| {
///     seen.borrow_mut().push(info.frame);
///     seen.borrow().len() < 3
/// });
/// for _ in 0..3 {
///     FrameScheduler::process_frames().unwrap();
/// }
/// assert_eq!(*frames.borrow(), [0, 1, 2]);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct FrameInfo {
    /// When the frame started, on a steady beat: it can differ from the clock by a little jitter.
    pub time: Instant,
    /// Time since the previous frame, or since the ticker was registered on its first frame.
    pub delta: Duration,
    /// Frame number since startup.
    pub frame: u64,
}

static FRAME_SCHEDULED: AtomicBool = AtomicBool::new(false);
static ALL_CANVASES_SCHEDULED: AtomicBool = AtomicBool::new(false);
static PENDING_CANVASES: LazyLock<Mutex<HashSet<usize>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static FRAME_CALLBACK_COUNTER: AtomicU64 = AtomicU64::new(0);
static TICKER_COUNTER: AtomicU64 = AtomicU64::new(0);
static FRAME_COUNTER: AtomicU64 = AtomicU64::new(0);
static CLOCK: LazyLock<Mutex<FrameClock>> = LazyLock::new(|| Mutex::new(FrameClock::new()));
/// Epoch for the frame clock. Frame times are counted from here.
static ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);
static REQUEST_FRAME_HOOK: LazyLock<Mutex<RequestFrameHook>> = LazyLock::new(|| Mutex::new(None));

thread_local! {
    static CANVAS_REGISTRY: RefCell<HashMap<usize, CanvasRedrawCallback>> =
        RefCell::new(HashMap::new());
    static FRAME_CALLBACKS: RefCell<HashMap<FrameCallbackId, FrameCallback>> =
        RefCell::new(HashMap::new());
    static TICKERS: RefCell<HashMap<TickerId, Ticker>> = RefCell::new(HashMap::new());
}

struct Ticker {
    tick: TickerFn,
    /// When it was registered, until its first frame.
    since: Rc<Cell<Option<Instant>>>,
}

/// Requests frames and runs per-frame work. Has no state of its own: every method is an associated
/// function.
///
/// The platform calls [`FrameScheduler::process_frames`] when a frame is due. Each request
/// (`schedule`, `schedule_canvas`, `wake`, a new ticker) sets a flag and calls the hook from
/// [`FrameScheduler::set_request_frame_hook`].
///
/// ```
/// use aurea_runtime::FrameScheduler;
/// use std::cell::Cell;
/// use std::rc::Rc;
///
/// let frames = Rc::new(Cell::new(0));
/// let counted = Rc::clone(&frames);
/// let id = FrameScheduler::register_frame_callback(move || counted.set(counted.get() + 1));
///
/// FrameScheduler::schedule();
/// FrameScheduler::process_frames().unwrap();
/// assert_eq!(frames.get(), 1);
///
/// FrameScheduler::unregister_frame_callback(id);
/// ```
pub struct FrameScheduler;

impl FrameScheduler {
    /// Sets the hook that wakes the platform when a frame is requested. It can run on any thread,
    /// and a new hook replaces the old one.
    ///
    /// ```
    /// use aurea_runtime::FrameScheduler;
    /// use std::sync::Arc;
    /// use std::sync::atomic::{AtomicUsize, Ordering};
    ///
    /// let requests = Arc::new(AtomicUsize::new(0));
    /// let counted = Arc::clone(&requests);
    /// FrameScheduler::set_request_frame_hook(move || {
    ///     counted.fetch_add(1, Ordering::Relaxed);
    /// });
    /// FrameScheduler::wake();
    /// assert_eq!(requests.load(Ordering::Relaxed), 1);
    /// ```
    pub fn set_request_frame_hook<F: Fn() + Send + Sync + 'static>(f: F) {
        *REQUEST_FRAME_HOOK
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// Runs the hook outside the lock, so a hook that schedules again doesn't deadlock.
    fn notify_platform() {
        let hook = REQUEST_FRAME_HOOK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Asks for a frame that repaints every canvas.
    pub fn schedule() {
        ALL_CANVASES_SCHEDULED.store(true, Ordering::Relaxed);
        FRAME_SCHEDULED.store(true, Ordering::Relaxed);
        Self::notify_platform();
    }

    /// Asks for a frame without dirtying any canvas. Frame callbacks and tickers still run.
    pub fn wake() {
        FRAME_SCHEDULED.store(true, Ordering::Relaxed);
        Self::notify_platform();
    }

    /// Asks for a frame that repaints the canvas `handle`, the key given to
    /// [`FrameScheduler::register_canvas`].
    pub fn schedule_canvas(handle: *mut c_void) {
        let mut pending = PENDING_CANVASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        pending.insert(handle as usize);
        FRAME_SCHEDULED.store(true, Ordering::Relaxed);
        drop(pending);
        Self::notify_platform();
    }

    /// Clears the scheduled flag. Returns whether it was set.
    ///
    /// ```
    /// use aurea_runtime::FrameScheduler;
    ///
    /// FrameScheduler::wake();
    /// assert!(FrameScheduler::is_scheduled());
    /// assert!(FrameScheduler::take());
    /// assert!(!FrameScheduler::is_scheduled());
    /// ```
    pub fn take() -> bool {
        FRAME_SCHEDULED.swap(false, Ordering::Relaxed)
    }

    /// Whether a frame is pending.
    pub fn is_scheduled() -> bool {
        FRAME_SCHEDULED.load(Ordering::Relaxed)
    }

    /// Registers the redraw callback for canvas `handle`. It runs when the canvas is scheduled, or
    /// on [`FrameScheduler::schedule`]. A second call for the same `handle` replaces the callback.
    /// An `Err` from it is logged with `log::warn`.
    ///
    /// ```
    /// use aurea_runtime::FrameScheduler;
    /// use std::cell::Cell;
    /// use std::ffi::c_void;
    /// use std::rc::Rc;
    ///
    /// // The key is only compared, never read through, so any non-null address will do.
    /// let key = std::ptr::without_provenance_mut::<c_void>(0x1000);
    /// let drawn = Rc::new(Cell::new(0));
    /// let counted = Rc::clone(&drawn);
    /// FrameScheduler::register_canvas(key, Rc::new(move || {
    ///     counted.set(counted.get() + 1);
    ///     Ok(())
    /// }));
    /// FrameScheduler::schedule_canvas(key);
    /// FrameScheduler::process_frames().unwrap();
    /// assert_eq!(drawn.get(), 1);
    /// FrameScheduler::unregister_canvas(key);
    /// ```
    pub fn register_canvas(handle: *mut c_void, callback: CanvasRedrawCallback) {
        CANVAS_REGISTRY.with(|r| r.borrow_mut().insert(handle as usize, callback));
    }

    /// Drops the redraw callback and any pending redraw for canvas `handle`.
    pub fn unregister_canvas(handle: *mut c_void) {
        CANVAS_REGISTRY.with(|r| r.borrow_mut().remove(&(handle as usize)));
        PENDING_CANVASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(handle as usize));
    }

    /// Registers a callback run on every processed frame, after the canvas redraws. It runs on the
    /// thread that registered it. Returns an id for [`FrameScheduler::unregister_frame_callback`].
    pub fn register_frame_callback<F>(callback: F) -> FrameCallbackId
    where
        F: Fn() + 'static,
    {
        let id = FrameCallbackId(FRAME_CALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed));
        FRAME_CALLBACKS.with(|c| c.borrow_mut().insert(id, Rc::new(callback)));
        id
    }

    /// Drops the per-frame callback `id`.
    pub fn unregister_frame_callback(id: FrameCallbackId) {
        FRAME_CALLBACKS.with(|c| c.borrow_mut().remove(&id));
    }

    /// Registers a ticker, run with each frame until it returns `false`. A ticker keeps frames
    /// coming, which makes it the way to run an animation. Its first `delta` counts from this
    /// call, not from idle time before it. Returns an id for [`FrameScheduler::unregister_ticker`].
    ///
    /// ```
    /// use aurea_runtime::FrameScheduler;
    /// use std::cell::Cell;
    /// use std::rc::Rc;
    ///
    /// let ticks = Rc::new(Cell::new(0));
    /// let count = Rc::clone(&ticks);
    /// FrameScheduler::register_ticker(move |_info| {
    ///     count.set(count.get() + 1);
    ///     count.get() < 3 // stop after the third frame
    /// });
    /// for _ in 0..3 {
    ///     FrameScheduler::process_frames().unwrap();
    /// }
    /// assert_eq!(ticks.get(), 3);
    /// ```
    pub fn register_ticker<F>(ticker: F) -> TickerId
    where
        F: FnMut(FrameInfo) -> bool + 'static,
    {
        let id = TickerId(TICKER_COUNTER.fetch_add(1, Ordering::Relaxed));
        TICKERS.with(|t| {
            t.borrow_mut().insert(
                id,
                Ticker {
                    tick: Rc::new(RefCell::new(ticker)),
                    since: Rc::new(Cell::new(Some(Instant::now()))),
                },
            )
        });
        FRAME_SCHEDULED.store(true, Ordering::Relaxed);
        Self::notify_platform();
        id
    }

    /// Drops the ticker `id`. It does not run again.
    ///
    /// ```
    /// use aurea_runtime::FrameScheduler;
    /// use std::cell::Cell;
    /// use std::rc::Rc;
    ///
    /// let ticks = Rc::new(Cell::new(0));
    /// let count = Rc::clone(&ticks);
    /// let id = FrameScheduler::register_ticker(move |_| {
    ///     count.set(count.get() + 1);
    ///     true
    /// });
    /// FrameScheduler::unregister_ticker(id);
    /// FrameScheduler::process_frames().unwrap();
    /// assert_eq!(ticks.get(), 0);
    /// ```
    pub fn unregister_ticker(id: TickerId) {
        TICKERS.with(|t| t.borrow_mut().remove(&id));
    }

    fn run_tickers(frame_info: FrameInfo) {
        let tickers: Vec<_> = TICKERS.with(|t| {
            t.borrow()
                .iter()
                .map(|(id, f)| (*id, Rc::clone(&f.tick), Rc::clone(&f.since)))
                .collect()
        });
        let mut to_remove = Vec::new();
        for (id, ticker_fn, since) in tickers {
            let mut info = frame_info;
            // The time before it existed may be seconds of idling.
            if let Some(since) = since.take() {
                info.delta = info.delta.min(info.time.saturating_duration_since(since));
            }
            let keep = (ticker_fn.borrow_mut())(info);
            if !keep {
                to_remove.push(id);
            }
        }
        for id in to_remove {
            Self::unregister_ticker(id);
        }
    }

    /// Runs one frame if one is scheduled, and does nothing otherwise.
    ///
    /// A frame advances the frame clock, runs the tickers, redraws the canvases that are due, runs
    /// the frame callbacks, and asks for another frame if tickers remain. Canvas redraw errors are
    /// logged, not returned.
    pub fn process_frames() -> Result<(), AureaError> {
        if !Self::take() {
            return Ok(());
        }

        let origin = *ORIGIN;
        let now = Instant::now().saturating_duration_since(origin);
        let (steady, delta) = CLOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .advance(now);
        let time = origin + steady;
        let frame = FRAME_COUNTER.fetch_add(1, Ordering::Relaxed);
        let frame_info = FrameInfo { time, delta, frame };

        Self::run_tickers(frame_info);

        Self::redraw_canvases();

        if TICKERS.with(|t| !t.borrow().is_empty()) {
            FRAME_SCHEDULED.store(true, Ordering::Relaxed);
            Self::notify_platform();
        }

        Ok(())
    }

    fn run_redraws(callbacks: Vec<CanvasRedrawCallback>) {
        for callback in callbacks {
            if let Err(e) = callback() {
                log::warn!("Canvas redraw error: {:?}", e);
            }
        }
    }

    fn redraw_canvases() {
        let process_all_canvases = ALL_CANVASES_SCHEDULED.swap(false, Ordering::Relaxed);
        let callbacks = CANVAS_REGISTRY.with(|registry| {
            let registry = registry.borrow();
            let mut pending = PENDING_CANVASES
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if process_all_canvases {
                pending.clear();
                drop(pending);
                registry.values().cloned().collect()
            } else {
                pending
                    .drain()
                    .filter_map(|handle| registry.get(&handle).cloned())
                    .collect()
            }
        });
        let global_callbacks: Vec<FrameCallback> =
            FRAME_CALLBACKS.with(|c| c.borrow().values().cloned().collect());

        Self::run_redraws(callbacks);

        for callback in global_callbacks {
            callback();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::LazyLock;
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::sleep;

    static TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    struct TestGuard {
        _guard: MutexGuard<'static, ()>,
    }

    impl TestGuard {
        fn new() -> Self {
            let guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            reset_scheduler_state();
            Self { _guard: guard }
        }
    }

    impl Drop for TestGuard {
        fn drop(&mut self) {
            reset_scheduler_state();
        }
    }

    fn reset_scheduler_state() {
        FRAME_SCHEDULED.store(false, Ordering::Relaxed);
        ALL_CANVASES_SCHEDULED.store(false, Ordering::Relaxed);
        FRAME_CALLBACK_COUNTER.store(0, Ordering::Relaxed);
        TICKER_COUNTER.store(0, Ordering::Relaxed);
        FRAME_COUNTER.store(0, Ordering::Relaxed);
        CANVAS_REGISTRY.with(|r| r.borrow_mut().clear());
        PENDING_CANVASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        FRAME_CALLBACKS.with(|c| c.borrow_mut().clear());
        TICKERS.with(|t| t.borrow_mut().clear());
        *CLOCK.lock().unwrap_or_else(PoisonError::into_inner) = FrameClock::new();
        *REQUEST_FRAME_HOOK
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn handle(id: usize) -> *mut c_void {
        id as *mut c_void
    }

    #[test]
    fn a_hook_that_schedules_again_does_not_deadlock() {
        let _guard = TestGuard::new();
        let calls = Arc::new(AtomicU64::new(0));
        let seen = Arc::clone(&calls);
        FrameScheduler::set_request_frame_hook(move || {
            if seen.fetch_add(1, Ordering::Relaxed) == 0 {
                FrameScheduler::schedule();
            }
        });
        FrameScheduler::schedule();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_new_ticker_does_not_get_the_idle_time_before_it() {
        let _guard = TestGuard::new();
        FRAME_SCHEDULED.store(true, Ordering::Relaxed);
        FrameScheduler::process_frames().expect("process");
        sleep(Duration::from_millis(120));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let theirs = Rc::clone(&seen);
        // Registered late, as an animation starting after a while with nothing to draw.
        let id = FrameScheduler::register_ticker(move |info| {
            theirs.borrow_mut().push(info.delta);
            true
        });
        FrameScheduler::process_frames().expect("process");
        sleep(Duration::from_millis(5));
        FrameScheduler::process_frames().expect("process");
        FrameScheduler::unregister_ticker(id);
        let seen = seen.borrow();
        assert!(seen[0] < Duration::from_millis(50), "first {:?}", seen[0]);
        assert!(seen[1] >= Duration::from_millis(5), "second {:?}", seen[1]);
    }

    #[test]
    fn a_frame_with_nothing_dirty_redraws_no_canvas() {
        let _guard = TestGuard::new();

        let redraws = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&redraws);
        FrameScheduler::register_canvas(
            handle(1),
            Rc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        FRAME_SCHEDULED.store(true, Ordering::Relaxed);
        FrameScheduler::process_frames().expect("process");

        assert_eq!(
            redraws.load(Ordering::Relaxed),
            0,
            "a canvas nobody dirtied was repainted anyway"
        );
    }

    #[test]
    fn only_the_dirty_canvas_is_redrawn() {
        let _guard = TestGuard::new();

        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));
        for (id, counter) in [(1usize, &first), (2usize, &second)] {
            let counted = Arc::clone(counter);
            FrameScheduler::register_canvas(
                handle(id),
                Rc::new(move || {
                    counted.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }),
            );
        }

        FrameScheduler::schedule_canvas(handle(1));
        FrameScheduler::process_frames().expect("process");

        assert_eq!(first.load(Ordering::Relaxed), 1);
        assert_eq!(second.load(Ordering::Relaxed), 0, "not dirty, not redrawn");
    }

    #[test]
    fn targeted_redraws_release_removed_idle_canvases_and_allow_rescheduling() {
        let _guard = TestGuard::new();
        let idle: CanvasRedrawCallback = Rc::new(|| Ok(()));
        let idle_owner = Rc::downgrade(&idle);
        FrameScheduler::register_canvas(handle(2), idle);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let first_seen = Rc::clone(&seen);
        FrameScheduler::register_canvas(
            handle(1),
            Rc::new(move || {
                first_seen.borrow_mut().push(1);
                FrameScheduler::unregister_canvas(handle(2));
                assert!(
                    idle_owner.upgrade().is_none(),
                    "idle canvas is not held by the frame snapshot"
                );
                FrameScheduler::unregister_canvas(handle(1));
                let next_seen = Rc::clone(&first_seen);
                FrameScheduler::register_canvas(
                    handle(3),
                    Rc::new(move || {
                        next_seen.borrow_mut().push(3);
                        Ok(())
                    }),
                );
                FrameScheduler::schedule_canvas(handle(3));
                Ok(())
            }),
        );
        FrameScheduler::schedule_canvas(handle(1));
        FrameScheduler::process_frames().expect("first frame");
        assert_eq!(*seen.borrow(), [1]);
        FrameScheduler::process_frames().expect("rescheduled frame");
        assert_eq!(*seen.borrow(), [1, 3]);
    }

    #[test]
    fn scheduling_all_redraws_every_canvas() {
        let _guard = TestGuard::new();

        let redraws = Arc::new(AtomicUsize::new(0));
        for id in 1..=2usize {
            let counted = Arc::clone(&redraws);
            FrameScheduler::register_canvas(
                handle(id),
                Rc::new(move || {
                    counted.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }),
            );
        }

        FrameScheduler::schedule();
        FrameScheduler::process_frames().expect("process");

        assert_eq!(redraws.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn targeted_schedule_processes_only_pending_canvas() {
        let _guard = TestGuard::new();
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));

        let first_count = first.clone();
        FrameScheduler::register_canvas(
            handle(1),
            Rc::new(move || {
                first_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        let second_count = second.clone();
        FrameScheduler::register_canvas(
            handle(2),
            Rc::new(move || {
                second_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        FrameScheduler::schedule_canvas(handle(1));
        FrameScheduler::process_frames().unwrap();

        assert_eq!(first.load(Ordering::Relaxed), 1);
        assert_eq!(second.load(Ordering::Relaxed), 0);

        FrameScheduler::unregister_canvas(handle(1));
        FrameScheduler::unregister_canvas(handle(2));
    }

    #[test]
    fn global_schedule_processes_all_canvases() {
        let _guard = TestGuard::new();
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));

        let first_count = first.clone();
        FrameScheduler::register_canvas(
            handle(3),
            Rc::new(move || {
                first_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        let second_count = second.clone();
        FrameScheduler::register_canvas(
            handle(4),
            Rc::new(move || {
                second_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        FrameScheduler::schedule_canvas(handle(3));
        FrameScheduler::schedule();
        FrameScheduler::process_frames().unwrap();

        assert_eq!(first.load(Ordering::Relaxed), 1);
        assert_eq!(second.load(Ordering::Relaxed), 1);

        FrameScheduler::unregister_canvas(handle(3));
        FrameScheduler::unregister_canvas(handle(4));
    }

    #[test]
    fn frame_callback_unregister_stops_invocation() {
        let _guard = TestGuard::new();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let id = FrameScheduler::register_frame_callback(move || {
            c.fetch_add(1, Ordering::Relaxed);
        });

        FrameScheduler::schedule();
        FrameScheduler::process_frames().unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 1);

        FrameScheduler::unregister_frame_callback(id);
        FrameScheduler::schedule();
        FrameScheduler::process_frames().unwrap();
        assert_eq!(
            count.load(Ordering::Relaxed),
            1,
            "callback must not fire after unregister"
        );
    }

    #[test]
    fn ticker_runs_until_false() {
        let _guard = TestGuard::new();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();

        FrameScheduler::register_ticker(move |_info| {
            let n = c.fetch_add(1, Ordering::Relaxed);
            n < 2
        });

        for _ in 0..4 {
            FrameScheduler::schedule();
            FrameScheduler::process_frames().unwrap();
        }

        assert_eq!(count.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn ticker_explicit_unregister() {
        let _guard = TestGuard::new();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let id = FrameScheduler::register_ticker(move |_| {
            c.fetch_add(1, Ordering::Relaxed);
            true
        });

        FrameScheduler::schedule();
        FrameScheduler::process_frames().unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 1);

        FrameScheduler::unregister_ticker(id);
        FrameScheduler::schedule();
        FrameScheduler::process_frames().unwrap();
        assert_eq!(
            count.load(Ordering::Relaxed),
            1,
            "ticker must not fire after unregister"
        );
    }
}
