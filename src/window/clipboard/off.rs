//! The clipboard without `clipboard`: nothing is read or written, and byte formats are unsupported.

use super::ClipboardData;
#[cfg(feature = "test-harness")]
use crate::ui::clipboard::{held_text, set_held};
use crate::{AureaError, AureaResult, image::ClipboardImage};

fn unsupported() -> AureaError {
    AureaError::unsupported("clipboard")
}

/// Unsupported without `clipboard`.
pub fn clear_clipboard() -> AureaResult<()> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn clipboard_formats(_max_bytes: usize) -> AureaResult<Vec<String>> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn clipboard_data(_format: &str, _max_bytes: usize) -> AureaResult<Option<Vec<u8>>> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn set_clipboard_data(_items: &[ClipboardData<'_>]) -> AureaResult<()> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn clipboard_image(_max_bytes: usize) -> AureaResult<Option<ClipboardImage>> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn set_clipboard_image(
    _image: &ClipboardImage,
    _extra: &[ClipboardData<'_>],
) -> AureaResult<()> {
    Err(unsupported())
}

/// Always `Ok(None)` without `clipboard`.
pub fn clipboard_text() -> AureaResult<Option<String>> {
    #[cfg(feature = "test-harness")]
    if let Some(held) = held_text() {
        return Ok(held);
    }
    Ok(None)
}

/// Unsupported without `clipboard`.
pub fn set_clipboard_text(_text: &str) -> AureaResult<()> {
    #[cfg(feature = "test-harness")]
    if set_held(_text) {
        return Ok(());
    }
    Err(unsupported())
}
