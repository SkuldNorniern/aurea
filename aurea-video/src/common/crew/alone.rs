//! Everything on the thread that asks for it.

use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::Error;

pub(crate) const fn threads(_pixels: u64) -> usize {
    1
}

pub(crate) fn each<T, R>(
    jobs: Vec<T>,
    _threads: usize,
    work: impl Fn(T) -> Result<R, Error>,
) -> Result<Vec<R>, Error> {
    jobs.into_iter().map(work).collect()
}

pub(crate) struct Giver<T>(Rc<RefCell<VecDeque<T>>>);

pub(crate) struct Taker<T>(Rc<RefCell<VecDeque<T>>>);

impl<T> Giver<T> {
    pub(crate) fn give(&self, value: T) {
        self.0.borrow_mut().push_back(value);
    }
}

impl<T> Taker<T> {
    pub(crate) fn take(&self) -> Option<T> {
        self.0.borrow_mut().pop_front()
    }
}

pub(crate) fn pipe<T>() -> (Giver<T>, Taker<T>) {
    let queue = Rc::new(RefCell::new(VecDeque::new()));
    (Giver(Rc::clone(&queue)), Taker(queue))
}
