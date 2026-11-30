//! Locks and lazy statics. With `std`, std's types. Without it, small spin locks with the same
//! names and shapes: nothing blocks, so a lock taken again on the same thread spins forever.

#[cfg(not(feature = "std"))]
mod off;

#[cfg(not(feature = "std"))]
pub use off::{LazyLock, LockResult, Mutex, MutexGuard, PoisonError};
#[cfg(feature = "std")]
pub use std::sync::{LazyLock, LockResult, Mutex, MutexGuard, PoisonError};
