//! Which thread owns the native UI.
//!
//! The first window claims it, and on Linux so does the first widget, canvas or clipboard call.
//! Closing the last window releases it, and another thread may claim it then, except on Apple,
//! where only the main thread ever may. Widgets an app still holds stay with the thread that made
//! them: on Linux, do not move the UI to another thread after that.

use aurea_foundation::{AureaError, AureaResult};
use log::error;
use std::sync::PoisonError;
use std::sync::{LazyLock, Mutex};
use std::thread::{ThreadId, current};

#[cfg(any(
    target_vendor = "apple",
    all(target_os = "linux", feature = "clipboard")
))]
use std::os::raw::c_int;
#[cfg(all(target_os = "linux", feature = "clipboard"))]
use std::process;

static UI_THREAD: LazyLock<Owner> = LazyLock::new(Owner::default);

/// The thread that claimed the UI, if any.
#[derive(Default)]
struct Owner(Mutex<Option<ThreadId>>);

impl Owner {
    fn set(&self, thread: Option<ThreadId>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = thread;
    }

    fn is_current(&self) -> Option<bool> {
        let owner = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        owner.map(|id| id == current().id())
    }
}

pub(crate) fn claim() -> AureaResult<()> {
    if !is_process_main_thread() {
        return Err(AureaError::NotMainThread);
    }
    UI_THREAD.set(Some(current().id()));
    Ok(())
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn is_process_main_thread() -> bool {
    true
}

#[cfg(target_vendor = "apple")]
pub(crate) fn is_process_main_thread() -> bool {
    unsafe extern "C" {
        fn pthread_main_np() -> c_int;
    }
    unsafe { pthread_main_np() != 0 }
}

pub(crate) fn release() {
    UI_THREAD.set(None);
}

/// Whether any thread has claimed the UI.
#[cfg(all(target_os = "linux", feature = "clipboard"))]
pub(crate) fn is_claimed() -> bool {
    UI_THREAD.is_current().is_some()
}

#[cfg(all(target_os = "linux", feature = "clipboard"))]
pub(crate) fn is_linux_main_thread() -> bool {
    unsafe extern "C" {
        safe fn gettid() -> c_int;
    }
    gettid().cast_unsigned() == process::id()
}

/// Whether the calling thread owns the native UI. Before the UI is claimed, every thread counts.
pub fn is_ui_thread() -> bool {
    UI_THREAD.is_current().unwrap_or(true)
}

/// [`AureaError::NotMainThread`] on a thread that may not touch the UI. Before the UI is claimed
/// that is any thread but, on Apple, the main one.
pub(crate) fn require() -> AureaResult<()> {
    if UI_THREAD
        .is_current()
        .unwrap_or_else(is_process_main_thread)
    {
        Ok(())
    } else {
        Err(AureaError::NotMainThread)
    }
}

/// For a call that can return no error: false off the UI thread, after logging it, and the caller
/// does nothing. Debug builds panic.
pub(crate) fn allowed(operation: &str) -> bool {
    if require().is_ok() {
        return true;
    }
    error!(
        "aurea: {operation} was called from a non-UI thread; native window \
         systems require UI calls on the thread that initialised the platform"
    );
    debug_assert!(
        false,
        "{operation} called off the UI thread, see aurea::platform::ui_thread"
    );
    false
}

/// [`allowed`] for methods of types that cannot leave the UI thread.
pub(crate) fn check(operation: &str) {
    let _ = allowed(operation);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn the_ui_thread_follows_whoever_claims_it() {
        // its own owner: other tests make UI objects meanwhile
        let owner = Owner::default();
        assert_eq!(owner.is_current(), None, "nothing is claimed");
        owner.set(Some(current().id()));
        assert_eq!(owner.is_current(), Some(true));
        thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(owner.is_current(), Some(false));
                owner.set(Some(current().id()));
                assert_eq!(owner.is_current(), Some(true));
            });
        });
        assert_eq!(
            owner.is_current(),
            Some(false),
            "the first thread should have lost it"
        );
    }
}
