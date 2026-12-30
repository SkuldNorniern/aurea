//! Threads that wait for work, so that none is started for each picture.

use alloc::vec::Vec;
use core::hint::spin_loop;
use core::mem::transmute;
use core::time::Duration;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{Builder, available_parallelism};

use crate::Error;

const MOST: usize = 8;
/// How long a thread waits for more before it ends.
const PATIENCE: Duration = Duration::from_secs(5);

/// How many threads a picture of so many pixels is worth.
pub(crate) fn threads(pixels: u64) -> usize {
    /// Pixels that take longer than it takes to wake a thread.
    const ENOUGH: u64 = 1 << 18;
    let worth = usize::try_from(pixels / ENOUGH).unwrap_or(MOST).min(MOST);
    if worth < 2 {
        return 1;
    }
    available_parallelism().map_or(1, |there| there.get().min(worth))
}

/// Work that some threads may do at once.
struct Order {
    number: u64,
    /// It is there until `busy` is 0 and nobody else may begin, see [`share`].
    run: &'static (dyn Fn() + Sync),
    /// How many more threads may begin.
    open: usize,
    /// How many are at it.
    busy: usize,
    has_panicked: bool,
}

struct Board {
    orders: Vec<Order>,
    next: u64,
    waiting: usize,
}

static BOARD: Mutex<Board> = Mutex::new(Board {
    orders: Vec::new(),
    next: 0,
    waiting: 0,
});
/// There is an order.
static MORE: Condvar = Condvar::new();
/// Somebody is done.
static DONE: Condvar = Condvar::new();

fn board() -> MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Board {
    fn order(&mut self, number: u64) -> Option<&mut Order> {
        self.orders.iter_mut().find(|order| order.number == number)
    }
}

/// What a thread does until there is nothing for a while.
fn help() {
    let mut there = board();
    loop {
        let Some(order) = there.orders.iter_mut().find(|order| order.open > 0) else {
            there.waiting += 1;
            let (back, waited) = MORE
                .wait_timeout(there, PATIENCE)
                .unwrap_or_else(PoisonError::into_inner);
            there = back;
            there.waiting -= 1;
            if waited.timed_out() && there.orders.iter().all(|order| order.open == 0) {
                return;
            }
            continue;
        };
        order.open -= 1;
        order.busy += 1;
        let (number, run) = (order.number, order.run);
        drop(there);
        let has_panicked = catch_unwind(AssertUnwindSafe(run)).is_err();
        there = board();
        if let Some(order) = there.order(number) {
            order.busy -= 1;
            order.has_panicked |= has_panicked;
        }
        DONE.notify_all();
    }
}

/// Runs `run` here and on up to so many other threads, until all of them are back.
#[allow(unsafe_code)]
fn share(run: &(dyn Fn() + Sync), others: usize) {
    // SAFETY: only an order has it, and that is taken away below when no thread is at it any more and
    // none can begin. Nothing in between leaves this function.
    let run_long = unsafe { transmute::<&(dyn Fn() + Sync), &'static (dyn Fn() + Sync)>(run) };
    let mut there = board();
    let number = there.next;
    there.next += 1;
    there.orders.push(Order {
        number,
        run: run_long,
        open: others,
        busy: 0,
        has_panicked: false,
    });
    let missing = others.saturating_sub(there.waiting);
    drop(there);
    MORE.notify_all();
    for _ in 0..missing {
        // the others do it where no thread can be started
        if Builder::new().spawn(help).is_err() {
            break;
        }
    }
    let own = catch_unwind(AssertUnwindSafe(run));
    let mut there = board();
    if let Some(order) = there.order(number) {
        order.open = 0;
    }
    while there.order(number).is_some_and(|order| order.busy > 0) {
        there = DONE.wait(there).unwrap_or_else(PoisonError::into_inner);
    }
    let at = there.orders.iter().position(|order| order.number == number);
    let order = at.map(|at| there.orders.swap_remove(at));
    drop(there);
    if let Err(panic) = own {
        resume_unwind(panic);
    }
    assert!(
        !order.is_some_and(|order| order.has_panicked),
        "a thread that decodes panicked"
    );
}

/// Does all `jobs` on up to so many threads, begun in their order. Gives what they give, in any order.
pub(crate) fn each<T: Send, R: Send>(
    jobs: Vec<T>,
    threads: usize,
    work: impl Fn(T) -> Result<R, Error> + Sync,
) -> Result<Vec<R>, Error> {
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
    share(&run, others);
    done.into_inner().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Giver<T>(Sender<T>);

pub(crate) struct Taker<T>(Receiver<T>);

impl<T> Giver<T> {
    pub(crate) fn give(&self, value: T) {
        // nobody takes it after an error
        let _ = self.0.send(value);
    }
}

impl<T> Taker<T> {
    /// Waits for the next one. `None` when there are no more.
    pub(crate) fn take(&self) -> Option<T> {
        /// It takes longer to wake a thread than most values do to come.
        const TURNS: usize = 20_000;
        for _ in 0..TURNS {
            match self.0.try_recv() {
                Ok(value) => return Some(value),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => spin_loop(),
            }
        }
        self.0.recv().ok()
    }
}

/// Hands values from one job to one behind it.
pub(crate) fn pipe<T>() -> (Giver<T>, Taker<T>) {
    let (giver, taker) = channel();
    (Giver(giver), Taker(taker))
}
