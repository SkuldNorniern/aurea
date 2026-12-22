//! A few worker threads for blocking jobs, started on demand. An idle one retires.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send>;

/// How long a worker waits for a job before it retires.
const IDLE: Duration = Duration::from_secs(5);

struct Pool {
    jobs: VecDeque<Job>,
    threads: usize,
    idle: usize,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    jobs: VecDeque::new(),
    threads: 0,
    idle: 0,
});
static WORK: Condvar = Condvar::new();

fn lock() -> MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(PoisonError::into_inner)
}

fn limit() -> usize {
    thread::available_parallelism()
        .map_or(2, usize::from)
        .clamp(2, 4)
}

/// Runs `job` on a worker, starting one when none is idle and the pool is under its limit. Runs
/// it here when no worker can start.
pub(super) fn run(job: Job) {
    let mut pool = lock();
    pool.jobs.push_back(job);
    if pool.idle < pool.jobs.len() && pool.threads < limit() {
        let started = thread::Builder::new()
            .name("aurea-task".into())
            .spawn(work)
            .is_ok();
        if started {
            pool.threads += 1;
        } else if pool.threads == 0 {
            let job = pool.jobs.pop_back();
            drop(pool);
            if let Some(job) = job {
                job();
            }
            return;
        }
    }
    drop(pool);
    WORK.notify_one();
}

fn work() {
    let mut pool = lock();
    loop {
        if let Some(job) = pool.jobs.pop_front() {
            drop(pool);
            job();
            pool = lock();
            continue;
        }
        pool.idle += 1;
        let (guard, timeout) = WORK
            .wait_timeout(pool, IDLE)
            .unwrap_or_else(PoisonError::into_inner);
        pool = guard;
        pool.idle -= 1;
        if timeout.timed_out() && pool.jobs.is_empty() {
            pool.threads -= 1;
            return;
        }
    }
}
