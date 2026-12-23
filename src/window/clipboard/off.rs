//! The clipboard without `clipboard`: nothing is read or written, and byte formats are unsupported.

use super::ClipboardData;
#[cfg(feature = "test-harness")]
use crate::ui::clipboard::{held_text, hold};
use crate::{AureaError, AureaResult, image::ClipboardImage};

fn unsupported() -> AureaError {
    AureaError::unsupported("clipboard")
}

/// Unsupported without `clipboard`.
pub fn clear() -> AureaResult<()> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn formats(_max_bytes: usize) -> AureaResult<Vec<String>> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn data(_format: &str, _max_bytes: usize) -> AureaResult<Option<Vec<u8>>> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn set_data(_items: &[ClipboardData<'_>]) -> AureaResult<()> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn image(_max_bytes: usize) -> AureaResult<Option<ClipboardImage>> {
    Err(unsupported())
}

/// Unsupported without `clipboard`.
pub fn set_image(_image: &ClipboardImage, _extra: &[ClipboardData<'_>]) -> AureaResult<()> {
    Err(unsupported())
}

/// Always `Ok(None)` without `clipboard`.
pub fn text() -> AureaResult<Option<String>> {
    #[cfg(feature = "test-harness")]
    if let Some(held) = held_text() {
        return Ok(held);
    }
    Ok(None)
}

/// Unsupported without `clipboard`.
pub fn set_text(_text: &str) -> AureaResult<()> {
    #[cfg(feature = "test-harness")]
    if hold(&[ClipboardData {
        format: "text/plain",
        bytes: _text.as_bytes(),
    }]) {
        return Ok(());
    }
    Err(unsupported())
}
