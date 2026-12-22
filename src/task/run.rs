//! The UI thread's table of futures, and the queue of ones to poll next.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::mem::forget;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Wake, Waker};
use std::thread::{self, ThreadId};

use crate::dispatch::{run_queued, wake_host};

type Local = Pin<Box<dyn Future<Output = ()>>>;

/// A task from its spawn until it ends or is cancelled.
struct Entry {
    /// Out of the table while it is polled, which may run a loop of its own, as a dialog does.
    future: Option<Local>,
    /// Woken in such a loop: polled again once the running poll returns.
    again: bool,
    wake: Arc<Wakeup>,
}

thread_local! {
    static TASKS: RefCell<HashMap<u64, Entry>> = RefCell::new(HashMap::new());
}

static NEXT: AtomicU64 = AtomicU64::new(1);
/// Tasks to poll, with the thread that owns each.
static READY: Mutex<VecDeque<(ThreadId, u64)>> = Mutex::new(VecDeque::new());

fn lock_ready() -> MutexGuard<'static, VecDeque<(ThreadId, u64)>> {
    READY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a task's waker does, from any thread: queue one poll and wake the loop.
struct Wakeup {
    id: u64,
    owner: ThreadId,
    queued: AtomicBool,
}

impl Wakeup {
    fn queue(&self) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            lock_ready().push_back((self.owner, self.id));
            wake_host();
        }
    }
}

impl Wake for Wakeup {
    fn wake(self: Arc<Self>) {
        self.queue();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.queue();
    }
}

/// Puts `future` in this thread's table and queues its first poll.
pub(super) fn insert(future: Local) -> u64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let wake = Arc::new(Wakeup {
        id,
        owner: thread::current().id(),
        queued: AtomicBool::new(false),
    });
    let entry = Entry {
        future: Some(future),
        again: false,
        wake: Arc::clone(&wake),
    };
    TASKS.with(|tasks| tasks.borrow_mut().insert(id, entry));
    wake.queue();
    id
}

/// Ends task `id`. Its future is dropped now, or when its running poll returns.
pub(super) fn cancel(id: u64) {
    // dropped outside the borrow: dropping a future may touch the table
    let gone = TASKS.with(|tasks| tasks.borrow_mut().remove(&id));
    drop(gone);
}

/// Polls each task of this thread that was woken since the last call.
pub(crate) fn run_ready() {
    let me = thread::current().id();
    let count = lock_ready()
        .iter()
        .filter(|(owner, _)| *owner == me)
        .count();
    let next = || {
        let mut ready = lock_ready();
        let at = ready.iter().position(|(owner, _)| *owner == me)?;
        ready.remove(at).map(|(_, id)| id)
    };
    run_queued(count, next, poll);
}

/// Whether a task of this thread waits to be polled.
pub(crate) fn ready() -> bool {
    let me = thread::current().id();
    lock_ready().iter().any(|(owner, _)| *owner == me)
}

fn poll(id: u64) {
    let taken = TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let entry = tasks.get_mut(&id)?;
        let future = entry.future.take();
        entry.again = future.is_none();
        Some((future?, Arc::clone(&entry.wake)))
    });
    let Some((mut future, wake)) = taken else {
        return;
    };
    // a wake from here on queues another poll
    wake.queued.store(false, Ordering::Release);
    let waker = Waker::from(Arc::clone(&wake));
    let end = EndOnPanic(id);
    let done = future
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_ready();
    forget(end);
    if done {
        cancel(id);
        return;
    }
    // no entry any more: cancelled meanwhile, and the future is dropped here
    let again = TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let entry = tasks.get_mut(&id)?;
        entry.future = Some(future);
        Some(entry.again)
    });
    if again == Some(true) {
        wake.queued.store(false, Ordering::Release);
        wake.queue();
    }
}

/// Ends a task whose poll panics.
struct EndOnPanic(u64);

impl Drop for EndOnPanic {
    fn drop(&mut self) {
        cancel(self.0);
    }
}
