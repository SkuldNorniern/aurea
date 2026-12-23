//! Futures run on the UI thread, blocking work run beside it, and calls sent to the UI thread from
//! others.
//!
//! A task is polled on the event loop's turns, so it may hold `Rc`s and touch UI state between
//! awaits. Waking one, from any thread, queues a poll and wakes the loop the way
//! [`on_ui_thread`] does. Woken tasks are polled one at a time, and one that
//! opens a dialog does not stop the others.
//!
//! ```rust,no_run
//! use std::time::Duration;
//!
//! let task = aurea::task::spawn(async {
//!     aurea::task::sleep(Duration::from_millis(200)).await;
//!     let sum = aurea::task::spawn_blocking(|| (1..=1000u64).sum::<u64>()).await;
//!     println!("{sum}, on the UI thread");
//! });
//! assert!(!task.is_finished());
//! ```

mod pool;
mod run;
mod timer;

use std::cell::RefCell;
use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::thread::Result as ThreadResult;
use std::time::Duration;

#[cfg(all(any(target_os = "ios", target_os = "android"), feature = "ui-core"))]
use crate::app::redraw;
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
use crate::app::redraw_here;

pub use crate::dispatch::{
    LateWakeHandle, WakeHandle, after_frame, on_ui_thread, run_after, wake_canvas, wake_handle,
};
pub(crate) use run::{ready, run_ready};
pub use timer::Sleep;

struct Shared<T> {
    out: Option<T>,
    waker: Option<Waker>,
    done: bool,
    cancelled: bool,
}

/// A running task, on the UI thread. Dropping the handle lets the task go on; [`Self::cancel`]
/// stops it. A dialog or picker that gave the task stays on screen either way, and only its
/// answer is lost. Awaiting it gives what the task returns, and never ends for a cancelled one.
///
/// A struct that draws keeps it in a field and asks each frame:
///
/// ```
/// use aurea::task::Task;
/// use std::path::PathBuf;
///
/// struct Editor {
///     picking: Option<Task<Vec<PathBuf>>>,
///     files: Vec<PathBuf>,
/// }
///
/// impl Editor {
///     fn frame(&mut self) {
///         if let Some(task) = &self.picking
///             && let Some(paths) = task.try_take()
///         {
///             self.files = paths;
///             self.picking = None;
///         }
///     }
/// }
/// ```
#[must_use = "a task goes on without its handle, but its result is lost"]
#[derive(Debug)]
#[non_exhaustive]
pub struct Task<T> {
    id: u64,
    shared: Rc<RefCell<Shared<T>>>,
}

impl<T> Debug for Shared<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Shared")
            .field("done", &self.done)
            .field("cancelled", &self.cancelled)
            .finish()
    }
}

impl<T> Task<T> {
    /// Whether the task has returned, or was cancelled.
    pub fn is_finished(&self) -> bool {
        let shared = self.shared.borrow();
        shared.done || shared.cancelled
    }

    /// Stops the task: its future is dropped, and it is not polled again. Nothing happens when
    /// it already finished.
    pub fn cancel(&self) {
        if self.is_finished() {
            return;
        }
        self.shared.borrow_mut().cancelled = true;
        run::cancel(self.id);
    }

    /// What the task returned, once, or `None` while it runs, after it was taken, or when it was
    /// cancelled.
    pub fn try_take(&self) -> Option<T> {
        self.shared.borrow_mut().out.take()
    }
}

impl<T> Future for Task<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut shared = self.shared.borrow_mut();
        match shared.out.take() {
            Some(out) => Poll::Ready(out),
            None => {
                shared.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// Runs `future` on the UI thread, polled whenever it is woken, first on the loop's next turn.
/// Call it on the UI thread.
///
/// ```rust,no_run
/// let task = aurea::task::spawn(async { 40 + 2 });
/// // later, on the UI thread:
/// if let Some(answer) = task.try_take() {
///     assert_eq!(answer, 42);
/// }
/// ```
pub fn spawn<T: 'static>(future: impl Future<Output = T> + 'static) -> Task<T> {
    let shared = Rc::new(RefCell::new(Shared {
        out: None,
        waker: None,
        done: false,
        cancelled: false,
    }));
    let sink = Rc::clone(&shared);
    let id = run::insert(Box::pin(async move {
        let out = future.await;
        finish(&sink, out);
    }));
    Task { id, shared }
}

/// Hands a task its result, wakes who awaits it and has app windows draw, so an
/// [`App`](crate::app::App) reads it with [`Task::try_take`] in its next frame.
fn finish<T>(shared: &RefCell<Shared<T>>, out: T) {
    let waker = {
        let mut shared = shared.borrow_mut();
        if shared.cancelled {
            return;
        }
        shared.out = Some(out);
        shared.done = true;
        shared.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
    // the task runs on the UI thread, where an answer is read
    #[cfg(all(
        not(any(target_os = "ios", target_os = "android")),
        feature = "ui-core"
    ))]
    redraw_here();
    #[cfg(all(any(target_os = "ios", target_os = "android"), feature = "ui-core"))]
    redraw();
}

/// The other end of a [`Task`] that no future runs: a dialog or picker answers through it.
/// Dropped unanswered, the task counts as cancelled.
pub(crate) struct Answer<T>(Rc<RefCell<Shared<T>>>);

impl<T> Answer<T> {
    pub(crate) fn give(self, value: T) {
        finish(&self.0, value);
    }
}

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        let mut shared = self.0.borrow_mut();
        if !shared.done {
            shared.cancelled = true;
        }
    }
}

/// A task and the [`Answer`] that finishes it.
pub(crate) fn later<T>() -> (Answer<T>, Task<T>) {
    let shared = Rc::new(RefCell::new(Shared {
        out: None,
        waker: None,
        done: false,
        cancelled: false,
    }));
    // no future in the table has this id, so `cancel` removes nothing
    let task = Task {
        id: u64::MAX,
        shared: Rc::clone(&shared),
    };
    (Answer(shared), task)
}

struct Slot<T> {
    out: Option<ThreadResult<T>>,
    waker: Option<Waker>,
}

/// The UI side of a blocking job.
struct Wait<T>(Arc<Mutex<Slot<T>>>);

impl<T> Future for Wait<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match slot.out.take() {
            Some(Ok(out)) => Poll::Ready(out),
            Some(Err(panic)) => {
                drop(slot);
                resume_unwind(panic)
            }
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// Runs `job` on a worker thread and gives its result as a task that finishes on the UI thread.
/// It takes a closure because that is how work moves to another thread, as with
/// [`std::thread::spawn`].
/// The workers are few, start when needed and retire when idle, so a job that waits long holds
/// one up. A panic in `job` comes out again where the task is polled. Call it on the UI thread.
///
/// ```rust,no_run
/// let size = aurea::task::spawn_blocking(|| std::fs::metadata("big.bin").map(|m| m.len()));
/// aurea::task::spawn(async move {
///     println!("{:?}", size.await);
/// });
/// ```
pub fn spawn_blocking<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    let slot = Arc::new(Mutex::new(Slot {
        out: None,
        waker: None,
    }));
    let theirs = Arc::clone(&slot);
    pool::run(Box::new(move || {
        let out = catch_unwind(AssertUnwindSafe(job));
        let waker = {
            let mut slot = theirs.lock().unwrap_or_else(PoisonError::into_inner);
            slot.out = Some(out);
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }));
    spawn(Wait(slot))
}

/// A future that is ready after `delay`, timed off the UI thread and woken like any other.
/// A spawned sleep is a timer an [`App`](crate::app::App) checks in its frames:
///
/// ```rust,no_run
/// use std::time::Duration;
///
/// let timer = aurea::task::spawn(aurea::task::sleep(Duration::from_secs(1)));
/// // in `App::draw`, once a second has passed:
/// if timer.try_take().is_some() {
///     println!("a second later");
/// }
/// ```
///
/// ```rust,no_run
/// use std::time::Duration;
///
/// aurea::task::spawn(async {
///     aurea::task::sleep(Duration::from_secs(1)).await;
///     println!("a second later");
/// });
/// ```
pub fn sleep(delay: Duration) -> Sleep {
    Sleep::new(delay)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;
    use std::time::Instant;

    /// Polls ready tasks until `done`, as the loop would between frames.
    fn pump(done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            run_ready();
            assert!(Instant::now() < end, "never finished");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_task_runs_on_the_next_turn_and_gives_its_result() {
        let task = spawn(async { 40 + 2 });
        assert!(!task.is_finished(), "not before the loop turns");
        assert!(ready());
        run_ready();
        assert!(task.is_finished());
        assert_eq!(task.try_take(), Some(42));
        assert_eq!(task.try_take(), None);
    }

    #[test]
    fn a_task_may_await_another_and_hold_rc() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let inner = spawn(async { 7 });
        let mine = Rc::clone(&seen);
        let outer = spawn(async move {
            let got = inner.await;
            mine.borrow_mut().push(got);
            mine.borrow_mut().len()
        });
        pump(|| outer.is_finished());
        assert_eq!(*seen.borrow(), [7]);
        assert_eq!(outer.try_take(), Some(1));
    }

    #[test]
    fn a_blocking_job_resolves_on_this_thread() {
        let me = thread::current().id();
        let job = spawn_blocking(|| (thread::current().id(), 5));
        let after = spawn(async move {
            let (worker, five) = job.await;
            (worker, five, thread::current().id())
        });
        pump(|| after.is_finished());
        let (worker, five, here) = after.try_take().expect("result");
        assert_ne!(worker, me, "ran on a worker");
        assert_eq!(five, 5);
        assert_eq!(here, me, "resumed on the UI thread");
    }

    #[test]
    fn a_job_that_panics_panics_where_it_is_polled() {
        let job = spawn_blocking(|| -> u8 { panic!("job") });
        let end = Instant::now() + Duration::from_secs(10);
        let caught = loop {
            if let Err(panic) = catch_unwind(run_ready) {
                break panic;
            }
            assert!(Instant::now() < end, "never panicked");
            thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(caught.downcast_ref::<&str>(), Some(&"job"));
        drop(job);
    }

    struct Dropped(Rc<AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn cancel_drops_the_future_and_it_is_not_polled_again() {
        let dropped = Rc::new(AtomicBool::new(false));
        let polls = Rc::new(AtomicUsize::new(0));
        let (held, count) = (Dropped(Rc::clone(&dropped)), Rc::clone(&polls));
        let task = spawn(async move {
            let _held = held;
            count.fetch_add(1, Ordering::SeqCst);
            sleep(Duration::from_secs(60)).await;
        });
        run_ready();
        assert_eq!(polls.load(Ordering::SeqCst), 1);
        assert!(!dropped.load(Ordering::SeqCst));
        task.cancel();
        assert!(dropped.load(Ordering::SeqCst), "dropped at once");
        assert!(task.is_finished());
        run_ready();
        assert_eq!(polls.load(Ordering::SeqCst), 1);
        assert_eq!(task.try_take(), None);
    }

    #[test]
    fn a_task_may_cancel_itself() {
        let dropped = Rc::new(AtomicBool::new(false));
        let me: Rc<RefCell<Option<Task<()>>>> = Rc::default();
        let (held, mine) = (Dropped(Rc::clone(&dropped)), Rc::clone(&me));
        let task: Task<()> = spawn(async move {
            let _held = held;
            if let Some(me) = mine.borrow().as_ref() {
                me.cancel();
            }
            sleep(Duration::from_secs(60)).await;
        });
        // a second handle to the task itself
        *me.borrow_mut() = Some(Task {
            id: task.id,
            shared: Rc::clone(&task.shared),
        });
        run_ready();
        assert!(dropped.load(Ordering::SeqCst));
        assert!(task.is_finished());
        me.borrow_mut().take();
    }

    struct Gate {
        open: Arc<AtomicBool>,
        waker: Arc<Mutex<Option<Waker>>>,
    }

    impl Future for Gate {
        type Output = ();

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.open.load(Ordering::SeqCst) {
                return Poll::Ready(());
            }
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            Poll::Pending
        }
    }

    #[test]
    fn a_wake_from_another_thread_queues_a_poll() {
        let open = Arc::new(AtomicBool::new(false));
        let waker = Arc::new(Mutex::new(None));
        let task = spawn(Gate {
            open: Arc::clone(&open),
            waker: Arc::clone(&waker),
        });
        run_ready();
        assert!(!task.is_finished());
        assert!(!ready(), "nothing woke it");
        let (open, waker) = (Arc::clone(&open), Arc::clone(&waker));
        thread::spawn(move || {
            open.store(true, Ordering::SeqCst);
            waker.lock().unwrap().take().expect("polled").wake();
        })
        .join()
        .expect("waker thread");
        assert!(ready(), "the wake queued a poll for this thread");
        run_ready();
        assert!(task.is_finished());
    }

    #[test]
    fn sleep_ends_after_its_time() {
        let started = Instant::now();
        let task = spawn(async {
            sleep(Duration::from_millis(40)).await;
            sleep(Duration::ZERO).await;
        });
        pump(|| task.is_finished());
        assert!(started.elapsed() >= Duration::from_millis(40));
    }

    #[test]
    fn sleeps_end_in_time_order() {
        let order = Rc::new(RefCell::new(Vec::new()));
        let tasks: Vec<_> = [60u64, 10, 35]
            .into_iter()
            .map(|ms| {
                let order = Rc::clone(&order);
                spawn(async move {
                    sleep(Duration::from_millis(ms)).await;
                    order.borrow_mut().push(ms);
                })
            })
            .collect();
        pump(|| tasks.iter().all(Task::is_finished));
        assert_eq!(*order.borrow(), [10, 35, 60]);
    }

    #[test]
    fn a_task_woken_or_cancelled_in_a_loop_of_its_own_poll_hears_it() {
        let polls = Rc::new(RefCell::new(0));
        let count = Rc::clone(&polls);
        let task = spawn(poll_fn(move |cx| {
            *count.borrow_mut() += 1;
            if *count.borrow() > 1 {
                return Poll::Ready(());
            }
            // as a dialog opened in the task does
            cx.waker().wake_by_ref();
            run_ready();
            Poll::Pending
        }));
        run_ready();
        run_ready();
        assert!(task.is_finished(), "polled again after the loop");
        assert_eq!(*polls.borrow(), 2);
    }

    #[test]
    fn a_task_that_panics_leaves_the_others_queued() {
        let _bad = spawn(async { panic!("the one that panics") });
        let good = spawn(async { 7 });
        assert!(catch_unwind(run_ready).is_err());
        run_ready();
        assert_eq!(good.try_take(), Some(7));
    }

    #[test]
    fn a_delay_past_the_clock_does_not_panic() {
        let task = spawn(sleep(Duration::MAX));
        run_ready();
        assert!(!task.is_finished());
        task.cancel();
    }
}
