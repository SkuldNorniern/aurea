//! One timer thread for every sleeping task. It starts with the first sleep and retires when idle.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

/// How long the thread waits with nothing to time before it retires.
const IDLE: Duration = Duration::from_secs(5);

/// Stands in for a delay past what the clock can count: thirty years.
const FAR: Duration = Duration::from_secs(30 * 365 * 24 * 60 * 60);

#[derive(Debug)]
struct Fire {
    done: bool,
    waker: Option<Waker>,
}

struct Due {
    at: Instant,
    seq: u64,
    fire: Arc<Mutex<Fire>>,
}

impl PartialEq for Due {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Due {}

impl PartialOrd for Due {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Due {
    // the heap is a max-heap and the soonest comes first
    fn cmp(&self, other: &Self) -> Ordering {
        (other.at, other.seq).cmp(&(self.at, self.seq))
    }
}

struct Timers {
    heap: BinaryHeap<Due>,
    running: bool,
    seq: u64,
}

static TIMERS: Mutex<Timers> = Mutex::new(Timers {
    heap: BinaryHeap::new(),
    running: false,
    seq: 0,
});
static CHANGED: Condvar = Condvar::new();

fn lock() -> MutexGuard<'static, Timers> {
    TIMERS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn add(at: Instant, fire: Arc<Mutex<Fire>>) {
    let mut timers = lock();
    timers.seq += 1;
    let seq = timers.seq;
    timers.heap.push(Due { at, seq, fire });
    if !timers.running {
        timers.running = thread::Builder::new()
            .name("aurea-timer".into())
            .spawn(run)
            .is_ok();
    }
    drop(timers);
    CHANGED.notify_one();
}

fn run() {
    let mut timers = lock();
    loop {
        let next = timers.heap.peek().map(|due| due.at);
        let now = Instant::now();
        match next {
            Some(at) if at <= now => {
                let Some(due) = timers.heap.pop() else {
                    continue;
                };
                drop(timers);
                let waker = {
                    let mut fire = due.fire.lock().unwrap_or_else(PoisonError::into_inner);
                    fire.done = true;
                    fire.waker.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
                timers = lock();
            }
            Some(at) => {
                timers = CHANGED
                    .wait_timeout(timers, at - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            None => {
                let (guard, timeout) = CHANGED
                    .wait_timeout(timers, IDLE)
                    .unwrap_or_else(PoisonError::into_inner);
                timers = guard;
                if timeout.timed_out() && timers.heap.is_empty() {
                    timers.running = false;
                    return;
                }
            }
        }
    }
}

/// A future that is ready once its time has come, from [`sleep`](super::sleep).
#[derive(Debug)]
#[non_exhaustive]
pub struct Sleep {
    at: Instant,
    fire: Option<Arc<Mutex<Fire>>>,
}

impl Sleep {
    pub(super) fn new(delay: Duration) -> Self {
        Self {
            at: Instant::now()
                .checked_add(delay)
                .unwrap_or_else(|| Instant::now() + FAR),
            fire: None,
        }
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let at = self.at;
        match &self.fire {
            Some(fire) => {
                let mut fire = fire.lock().unwrap_or_else(PoisonError::into_inner);
                if fire.done {
                    return Poll::Ready(());
                }
                fire.waker = Some(cx.waker().clone());
                Poll::Pending
            }
            None => {
                if Instant::now() >= at {
                    return Poll::Ready(());
                }
                let fire = Arc::new(Mutex::new(Fire {
                    done: false,
                    waker: Some(cx.waker().clone()),
                }));
                add(at, Arc::clone(&fire));
                self.fire = Some(fire);
                Poll::Pending
            }
        }
    }
}
