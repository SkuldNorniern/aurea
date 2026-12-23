//! The text clipboard fields use: the system's, or a test harness's own while it holds one.

use crate::window::clipboard;

/// Whether text can be copied and pasted at all.
pub(crate) fn built() -> bool {
    held::active() || clipboard::built()
}

/// The text on the clipboard, if any.
pub(crate) fn text() -> Option<String> {
    if held::active() {
        return held::text();
    }
    match clipboard::text() {
        Ok(text) => text,
        Err(e) => {
            log::warn!("clipboard: {e}");
            None
        }
    }
}

/// Whether there is text to paste, without reading it: iOS asks the user before a read. True where
/// the system does not tell.
pub(crate) fn has_text() -> bool {
    if held::active() {
        return held::text().is_some_and(|text| !text.is_empty());
    }
    built()
        && clipboard::formats(MAX_NAMES)
            .map_or(true, |names| names.iter().any(|name| is_text(name)))
}

/// Whether `format` is one of the names the systems give plain text.
fn is_text(format: &str) -> bool {
    const NAMES: [&str; 9] = [
        "CF_UNICODETEXT",
        "CF_TEXT",
        "CF_OEMTEXT",
        "UTF8_STRING",
        "STRING",
        "TEXT",
        "COMPOUND_TEXT",
        "NSStringPboardType",
        "public.text",
    ];
    format.starts_with("text/plain")
        || format.starts_with("public.") && format.ends_with("plain-text")
        || NAMES.contains(&format)
}

/// The most bytes of format names to read.
const MAX_NAMES: usize = 1 << 20;

/// Puts `text` on the clipboard.
pub(crate) fn set_text(text: &str) {
    if held::active() {
        held::set(text);
    } else if let Err(e) = clipboard::set_text(text) {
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

/// The names of what the held clipboard has, `None` while no harness holds one.
#[cfg(all(feature = "test-harness", feature = "clipboard"))]
pub(crate) fn held_formats() -> Option<Vec<String>> {
    held::active().then(held::formats)
}

/// What the held clipboard has as `format`, `None` while no harness holds one.
#[cfg(all(feature = "test-harness", feature = "clipboard"))]
pub(crate) fn held_data(format: &str) -> Option<Option<Vec<u8>>> {
    held::active().then(|| held::data(format))
}

/// Replaces the held clipboard with `items`; false while no harness holds one.
#[cfg(feature = "test-harness")]
pub(crate) fn hold(items: &[clipboard::ClipboardData<'_>]) -> bool {
    let items = items.iter().map(|item| (item.format, item.bytes));
    held::active().then(|| held::replace(items)).is_some()
}

/// A clipboard in memory that a harness puts in place of the system's, per thread.
#[cfg(any(test, feature = "test-harness"))]
mod held {
    use std::cell::{Cell, RefCell};
    use std::marker::PhantomData;

    const TEXT: &str = "text/plain";

    thread_local! {
        static ITEMS: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
        static HOLDERS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn active() -> bool {
        HOLDERS.get() > 0
    }

    pub(super) fn text() -> Option<String> {
        data(TEXT).and_then(|text| String::from_utf8(text).ok())
    }

    pub(super) fn set(text: &str) {
        replace([(TEXT, text.as_bytes())]);
    }

    pub(super) fn data(format: &str) -> Option<Vec<u8>> {
        ITEMS.with_borrow(|items| {
            let item = items.iter().find(|(name, _)| name == format);
            item.map(|(_, bytes)| bytes.clone())
        })
    }

    #[cfg(all(feature = "test-harness", feature = "clipboard"))]
    pub(super) fn formats() -> Vec<String> {
        ITEMS.with_borrow(|items| items.iter().map(|(name, _)| name.clone()).collect())
    }

    pub(super) fn replace<'a>(items: impl IntoIterator<Item = (&'a str, &'a [u8])>) {
        let items = items.into_iter();
        let items = items.map(|(name, bytes)| (name.to_owned(), bytes.to_vec()));
        ITEMS.set(items.collect());
    }

    /// Keeps the system clipboard out of reach on this thread until dropped. Holds nest and share
    /// one clipboard.
    pub(crate) struct Hold(PhantomData<*const ()>);

    impl Hold {
        pub(crate) fn new() -> Self {
            if HOLDERS.get() == 0 {
                ITEMS.take();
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
