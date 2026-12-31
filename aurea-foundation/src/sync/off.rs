//! Without `std`: spin locks for a single thread, and a lazy static that spins while another
//! caller initializes it. Same shapes as std's: `lock` returns a `LockResult`, but never `Err`,
//! because nothing here poisons. A panic that unwinds through a guard unlocks it, and the data may
//! be half-updated.

#![allow(unsafe_code)]

use core::cell::UnsafeCell;
use core::fmt::{self, Debug, Formatter};
use core::hint::spin_loop;
use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Std's poisoned-lock error. Never produced here; `into_inner` gives the guard back.
pub struct PoisonError<T> {
    guard: T,
}

impl<T> PoisonError<T> {
    /// The guard the poisoned lock was holding.
    pub fn into_inner(self) -> T {
        self.guard
    }
}

impl<T> Debug for PoisonError<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("PoisonError { .. }")
    }
}

/// Std's result of locking. Always `Ok` here.
pub type LockResult<T> = Result<T, PoisonError<T>>;

/// A mutual exclusion lock that spins.
pub struct Mutex<T: ?Sized> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: the lock hands the data to one caller at a time.
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}
// SAFETY: as above.
unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}

impl<T> Mutex<T> {
    /// A mutex holding `data`, unlocked.
    pub const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: ?Sized> Mutex<T> {
    /// Locks the mutex, spinning while it is held.
    pub fn lock(&self) -> LockResult<MutexGuard<'_, T>> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
        }
        Ok(MutexGuard { lock: self })
    }
}

impl<T: ?Sized> Debug for Mutex<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mutex").finish_non_exhaustive()
    }
}

/// Holds the lock; the data is reachable through it.
pub struct MutexGuard<'a, T: ?Sized> {
    lock: &'a Mutex<T>,
}

impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the guard holds the lock.
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the guard holds the lock exclusively.
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: ?Sized + Debug> Debug for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        Debug::fmt(&**self, f)
    }
}

const EMPTY: u8 = 0;
const INITIALIZING: u8 = 1;
const READY: u8 = 2;
/// `init` panicked; every later use panics too.
const POISONED: u8 = 3;

/// Marks the lock poisoned unless dropped after `READY` is stored, so a panicking `init` does not
/// leave other callers spinning.
struct Poison<'a>(&'a AtomicU8);

impl Drop for Poison<'_> {
    fn drop(&mut self) {
        if self.0.load(Ordering::Relaxed) == INITIALIZING {
            self.0.store(POISONED, Ordering::Release);
        }
    }
}

/// A value made on first use, once, by whichever caller gets there first.
pub struct LazyLock<T, F = fn() -> T> {
    state: AtomicU8,
    init: UnsafeCell<Option<F>>,
    value: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: the value is written once, before `READY` is published, and only read after.
unsafe impl<T: Sync + Send, F: Send> Sync for LazyLock<T, F> {}
// SAFETY: as above.
unsafe impl<T: Send, F: Send> Send for LazyLock<T, F> {}

impl<T, F> LazyLock<T, F> {
    /// A lazy value that `init` makes on first use.
    pub const fn new(init: F) -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            init: UnsafeCell::new(Some(init)),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }
}

impl<T, F: FnOnce() -> T> LazyLock<T, F> {
    /// The value, made now if nothing has made it yet.
    pub fn force(this: &Self) -> &T {
        if this.state.load(Ordering::Acquire) != READY {
            Self::initialize(this);
        }
        // SAFETY: `READY` means the value was written.
        unsafe { (*this.value.get()).assume_init_ref() }
    }

    fn initialize(this: &Self) {
        if this
            .state
            .compare_exchange(EMPTY, INITIALIZING, Ordering::Acquire, Ordering::Acquire)
            .is_ok()
        {
            let poison = Poison(&this.state);
            // SAFETY: only the caller that moved the state to `INITIALIZING` takes `init`.
            if let Some(init) = unsafe { (*this.init.get()).take() } {
                // SAFETY: nothing reads `value` before `READY` is published below.
                unsafe { (*this.value.get()).write(init()) };
            }
            this.state.store(READY, Ordering::Release);
            drop(poison);
        } else {
            loop {
                match this.state.load(Ordering::Acquire) {
                    READY => break,
                    // as std's LazyLock: `Deref` has no way to hand back an error
                    #[expect(clippy::panic)]
                    POISONED => panic!("LazyLock instance has previously been poisoned"),
                    _ => spin_loop(),
                }
            }
        }
    }
}

impl<T, F: FnOnce() -> T> Deref for LazyLock<T, F> {
    type Target = T;
    fn deref(&self) -> &T {
        Self::force(self)
    }
}

impl<T, F> Debug for LazyLock<T, F> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("LazyLock").finish_non_exhaustive()
    }
}

impl<T, F> Drop for LazyLock<T, F> {
    fn drop(&mut self) {
        if *self.state.get_mut() == READY {
            // SAFETY: `READY` means the value was written and is dropped only here.
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LazyLock;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn a_panicking_init_poisons_instead_of_spinning() {
        let lazy: LazyLock<u8, fn() -> u8> = LazyLock::new(|| panic!("init"));
        assert!(catch_unwind(AssertUnwindSafe(|| *lazy)).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| *lazy)).is_err());
    }
}
