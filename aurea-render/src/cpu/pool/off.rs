//! Without `std`: no threads, so every task runs on the caller's thread, in order.

/// One thread: the caller's.
pub(crate) fn cores() -> usize {
    1
}

/// Runs every task in order. Always finishes.
pub(crate) fn run<F: FnMut() + Send>(tasks: &mut [F]) -> bool {
    for task in tasks {
        task();
    }
    true
}

/// Nothing is held between frames.
pub(crate) fn release() {}
