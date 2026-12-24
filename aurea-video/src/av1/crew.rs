//! Work that is done on several threads, where there are any.

use alloc::vec::Vec;

use crate::Error;

/// How many threads a picture of so many pixels is worth, 1 without the feature `threads`.
#[cfg(feature = "threads")]
pub(super) fn threads(pixels: u64) -> usize {
    use std::thread::available_parallelism;

    /// Pixels that take longer than it takes to start a thread.
    const ENOUGH: u64 = 1 << 18;
    const MOST: usize = 8;
    let worth = usize::try_from(pixels / ENOUGH).unwrap_or(MOST).min(MOST);
    if worth < 2 {
        return 1;
    }
    available_parallelism().map_or(1, |there| there.get().min(worth))
}

#[cfg(not(feature = "threads"))]
pub(super) const fn threads(_pixels: u64) -> usize {
    1
}

/// Does all `jobs`, in any order, on up to so many threads. Gives what they give, in any order too.
#[cfg(feature = "threads")]
pub(super) fn each<T: Send, R: Send>(
    jobs: Vec<T>,
    threads: usize,
    work: impl Fn(T) -> Result<R, Error> + Sync,
) -> Result<Vec<R>, Error> {
    use std::sync::{Mutex, PoisonError};
    use std::thread::{Builder, scope};

    let others = threads.min(jobs.len()).saturating_sub(1);
    if others == 0 {
        return jobs.into_iter().map(work).collect();
    }
    let jobs = Mutex::new(jobs.into_iter());
    let done = Mutex::new(Ok(Vec::new()));
    let run = || {
        loop {
            let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some(job) = job else {
                return;
            };
            let result = work(job);
            let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
            match (&mut *done, result) {
                (Ok(all), Ok(one)) => all.push(one),
                (Ok(_), Err(error)) => *done = Err(error),
                (Err(_), _) => return,
            }
        }
    };
    scope(|scope| {
        for _ in 0..others {
            // the others do it where no thread can be started
            if Builder::new().spawn_scoped(scope, run).is_err() {
                break;
            }
        }
        run();
    });
    done.into_inner().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(not(feature = "threads"))]
pub(super) fn each<T, R>(
    jobs: Vec<T>,
    _threads: usize,
    work: impl Fn(T) -> Result<R, Error>,
) -> Result<Vec<R>, Error> {
    jobs.into_iter().map(work).collect()
}
