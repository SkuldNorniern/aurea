//! Clipboard text, RGBA8 images and application byte formats. With `clipboard` they reach the
//! native clipboard. Without it, [`text`] returns `None` and the other calls return `Unsupported`.
//! The reads that take a byte budget have [`DEFAULT_LIMIT`] as a starting point. Call these on
//! the UI thread; with `clipboard`, a call off it returns
//! [`AureaError::NotMainThread`](crate::AureaError::NotMainThread).
//!
//! ```rust,no_run
//! use aurea::clipboard;
//!
//! # fn main() -> aurea::AureaResult<()> {
//! clipboard::set_text("copied")?;
//! if let Some(text) = clipboard::text()? {
//!     println!("{text}");
//! }
//! # Ok(())
//! # }
//! ```

use crate::image;
pub use crate::image::ClipboardImage;

#[cfg(not(feature = "clipboard"))]
mod off;
#[cfg(feature = "clipboard")]
mod on;

#[cfg(not(feature = "clipboard"))]
pub use off::{clear, data, formats, image, set_data, set_image, set_text, text};
#[cfg(feature = "clipboard")]
pub use on::{clear, data, formats, image, set_data, set_image, set_text, text};

/// A byte budget for [`data`], [`formats`] and [`image`] that fits a large picture: 64 MiB.
pub const DEFAULT_LIMIT: usize = 64 << 20;

use crate::AureaResult;

/// Reads the clipboard text.
#[deprecated(since = "0.2.0", note = "use `clipboard::text`")]
pub fn clipboard_text() -> AureaResult<Option<String>> {
    text()
}

/// Replaces the clipboard text.
#[deprecated(since = "0.2.0", note = "use `clipboard::set_text`")]
pub fn set_clipboard_text(value: &str) -> AureaResult<()> {
    set_text(value)
}

/// Reads the clipboard image.
#[deprecated(since = "0.2.0", note = "use `clipboard::image`")]
pub fn clipboard_image(max_bytes: usize) -> AureaResult<Option<ClipboardImage>> {
    image(max_bytes)
}

/// Publishes an image, with `extra` formats.
#[deprecated(since = "0.2.0", note = "use `clipboard::set_image`")]
pub fn set_clipboard_image(
    picture: &ClipboardImage,
    extra: &[ClipboardData<'_>],
) -> AureaResult<()> {
    set_image(picture, extra)
}

/// Reads one format.
#[deprecated(since = "0.2.0", note = "use `clipboard::data`")]
pub fn clipboard_data(format: &str, max_bytes: usize) -> AureaResult<Option<Vec<u8>>> {
    data(format, max_bytes)
}

/// Replaces the clipboard with `items`.
#[deprecated(since = "0.2.0", note = "use `clipboard::set_data`")]
pub fn set_clipboard_data(items: &[ClipboardData<'_>]) -> AureaResult<()> {
    set_data(items)
}

/// Lists the format names.
#[deprecated(since = "0.2.0", note = "use `clipboard::formats`")]
pub fn clipboard_formats(max_bytes: usize) -> AureaResult<Vec<String>> {
    formats(max_bytes)
}

/// Clears the clipboard.
#[deprecated(since = "0.2.0", note = "use `clipboard::clear`")]
pub fn clear_clipboard() -> AureaResult<()> {
    clear()
}

/// Borrowed custom-format data to publish alongside other representations.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct ClipboardData<'a> {
    /// Format name of the custom data.
    pub format: &'a str,
    /// The data bytes.
    pub bytes: &'a [u8],
}

impl<'a> ClipboardData<'a> {
    /// `bytes` under the custom format `format`.
    pub const fn new(format: &'a str, bytes: &'a [u8]) -> Self {
        Self { format, bytes }
    }
}

/// Native error code when a read exceeds the caller's byte budget.
#[deprecated(
    since = "0.2.0",
    note = "errors are `AureaError::ReadLimitExceeded` now"
)]
pub const READ_LIMIT_EXCEEDED: i32 = image::READ_LIMIT_EXCEEDED;
/// Windows reports this while another process has the clipboard open.
#[deprecated(since = "0.2.0", note = "errors are `AureaError::ClipboardBusy` now")]
pub const CLIPBOARD_BUSY: i32 = -7;

/// Whether the clipboard is built in. Text fields check it before offering copy and paste.
#[allow(dead_code)]
pub(crate) const fn built() -> bool {
    cfg!(feature = "clipboard")
}
