//! The UI thread's table of futures, and the queue of ones to poll next.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Wake, Waker};
use std::thread::{self, ThreadId};

use crate::dispatch::wake_host;

type Local = Pin<Box<dyn Future<Output = ()>>>;

struct Entry {
    future: Local,
    wake: Arc<Wakeup>,
    waker: Waker,
}

thread_local! {
    static TASKS: RefCell<HashMap<u64, Entry>> = RefCell::new(HashMap::new());
    // the task being polled, and whether it was cancelled meanwhile
    static RUNNING: Cell<Option<u64>> = const { Cell::new(None) };
    static STOPPED: Cell<bool> = const { Cell::new(false) };
}

static NEXT: AtomicU64 = AtomicU64::new(1);
/// Tasks to poll, with the thread that owns each.
static READY: Mutex<Vec<(ThreadId, u64)>> = Mutex::new(Vec::new());

/// What a task's waker does, from any thread: queue one poll and wake the loop.
struct Wakeup {
    id: u64,
    owner: ThreadId,
    queued: AtomicBool,
}

impl Wakeup {
    fn queue(&self) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            READY
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((self.owner, self.id));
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
    let waker = Waker::from(Arc::clone(&wake));
    TASKS.with(|tasks| {
        tasks.borrow_mut().insert(
            id,
            Entry {
                future,
                wake: Arc::clone(&wake),
                waker,
            },
        )
    });
    wake.queue();
    id
}

/// Drops the future of task `id`, if it is still pending.
pub(super) fn cancel(id: u64) {
    if RUNNING.with(Cell::get) == Some(id) {
        STOPPED.with(|stopped| stopped.set(true));
        return;
    }
    // dropped outside the borrow: dropping a future may touch the table
    let gone = TASKS.with(|tasks| tasks.borrow_mut().remove(&id));
    drop(gone);
}

/// Polls each task of this thread that was woken since the last call.
pub(crate) fn run_ready() {
    let me = thread::current().id();
    let ids: Vec<u64> = {
        let mut ready = READY.lock().unwrap_or_else(PoisonError::into_inner);
        let mut mine = Vec::new();
        ready.retain(|&(owner, id)| {
            let ours = owner == me;
            if ours {
                mine.push(id);
            }
            !ours
        });
        mine
    };
    for id in ids {
        poll(id);
    }
}

/// Whether a task of this thread waits to be polled.
pub(crate) fn ready() -> bool {
    let me = thread::current().id();
    READY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|&(owner, _)| owner == me)
}

fn poll(id: u64) {
    let Some(mut entry) = TASKS.with(|tasks| tasks.borrow_mut().remove(&id)) else {
        return;
    };
    // a wake from here on queues another poll
    entry.wake.queued.store(false, Ordering::Release);
    RUNNING.with(|running| running.set(Some(id)));
    let done = {
        let _clear = Clear;
        let mut cx = Context::from_waker(&entry.waker);
        entry.future.as_mut().poll(&mut cx).is_ready()
    };
    if !done && !STOPPED.with(|stopped| stopped.replace(false)) {
        TASKS.with(|tasks| tasks.borrow_mut().insert(id, entry));
    } else {
        STOPPED.with(|stopped| stopped.set(false));
    }
}

/// Clears the running mark even when the poll panics.
struct Clear;

impl Drop for Clear {
    fn drop(&mut self) {
        RUNNING.with(|running| running.set(None));
    }
}
