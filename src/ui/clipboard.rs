//! The text clipboard fields use: the system's, or a test harness's own while it holds one.

use crate::window::{clipboard, clipboard_text, set_clipboard_text};

/// Whether text can be copied and pasted at all.
pub(crate) fn built() -> bool {
    held::active() || clipboard::built()
}

/// The text on the clipboard, if any.
pub(crate) fn text() -> Option<String> {
    if held::active() {
        return held::text();
    }
    match clipboard_text() {
        Ok(text) => text,
        Err(e) => {
            log::warn!("clipboard: {e}");
            None
        }
    }
}

/// Puts `text` on the clipboard.
pub(crate) fn set_text(text: &str) {
    if held::active() {
        held::set(text);
    } else if let Err(e) = set_clipboard_text(text) {
        log::warn!("clipboard: {e}");
    }
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) use held::Hold;

/// The text of the held clipboard, for the public clipboard calls: `None` while no harness holds
/// one, `Some(None)` when it is empty.
#[cfg(feature = "test-harness")]
pub(crate) fn held_text() -> Option<Option<String>> {
    held::active().then(|| held::text().filter(|text| !text.is_empty()))
}

/// Puts `text` on the held clipboard; false while no harness holds one.
#[cfg(feature = "test-harness")]
pub(crate) fn set_held(text: &str) -> bool {
    held::active().then(|| held::set(text)).is_some()
}

/// A clipboard in memory that a harness puts in place of the system's, per thread.
#[cfg(any(test, feature = "test-harness"))]
mod held {
    use std::cell::{Cell, RefCell};
    use std::marker::PhantomData;

    thread_local! {
        static TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
        static HOLDERS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn active() -> bool {
        HOLDERS.get() > 0
    }

    pub(super) fn text() -> Option<String> {
        TEXT.with_borrow(Clone::clone)
    }

    pub(super) fn set(text: &str) {
        TEXT.with_borrow_mut(|held| *held = Some(text.to_owned()));
    }

    /// Keeps the system clipboard out of reach on this thread until dropped. Holds nest and share
    /// one clipboard.
    pub(crate) struct Hold(PhantomData<*const ()>);

    impl Hold {
        pub(crate) fn new() -> Self {
            if HOLDERS.get() == 0 {
                TEXT.with_borrow_mut(Option::take);
            }
            HOLDERS.set(HOLDERS.get() + 1);
            Self(PhantomData)
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            HOLDERS.set(HOLDERS.get() - 1);
        }
    }
}

#[cfg(not(any(test, feature = "test-harness")))]
mod held {
    pub(super) fn active() -> bool {
        false
    }

    pub(super) fn text() -> Option<String> {
        None
    }

    pub(super) fn set(_: &str) {}
}
