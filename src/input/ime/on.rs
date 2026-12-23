//! Input method composition and the candidate window's place.

use std::ops::Range;
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;

use crate::ffi::{
    ng_platform_window_end_ime_composition, ng_platform_window_set_ime_allowed,
    ng_platform_window_set_ime_cursor_area, ng_platform_window_set_ime_text,
};
use crate::input::c_string;
use crate::window::native::plain_status;
use crate::window::push_window_event;
use crate::{AureaError, AureaResult, Rect, WindowEvent};

/// Queues preedit `text` for `window`, with the cursor at byte `cursor` if that lands on a
/// character.
pub(crate) fn deliver(window: *mut c_void, text: *const c_char, cursor: c_int) {
    let text = c_string(text).unwrap_or_default();
    let event = WindowEvent::ImePreedit {
        cursor: cursor_at(&text, cursor),
        text,
    };
    push_window_event(window, event);
}

/// Queues the input method's request to select characters `from` to `to`, and to delete them when
/// `remove`.
pub(crate) fn select(window: *mut c_void, from: c_int, to: c_int, remove: bool) {
    push_window_event(window, WindowEvent::ImeSelect { from, to });
    if remove {
        let text = String::new();
        push_window_event(window, WindowEvent::TextInput { text });
    }
}

/// The event for preedit `text` from a mobile keyboard, with the cursor at byte `cursor` if that
/// lands on a character.
pub(crate) fn composing(text: String, cursor: c_int) -> Option<WindowEvent> {
    Some(WindowEvent::ImePreedit {
        cursor: cursor_at(&text, cursor),
        text,
    })
}

/// Tells the input method of `handle` where the caret is, so its candidate window opens beside it.
pub(crate) fn set_cursor_area(handle: *mut c_void, area: Rect) -> AureaResult<()> {
    let result = unsafe {
        ng_platform_window_set_ime_cursor_area(handle, area.x, area.y, area.width, area.height)
    };
    plain_status(result)
}

/// Gives the input method of `handle` the text around the caret and the selection in it, or none.
pub(crate) fn set_text(
    handle: *mut c_void,
    around: Option<(&str, Range<usize>)>,
) -> AureaResult<()> {
    let Some((text, selection)) = around else {
        return plain_status(unsafe {
            ng_platform_window_set_ime_text(handle, ptr::null(), 0, 0, 0)
        });
    };
    if text.get(selection.clone()).is_none() {
        return Err(AureaError::InvalidTextRange);
    }
    let length = offset(text.len())?;
    let (start, end) = (offset(selection.start)?, offset(selection.end)?);
    let bytes = text.as_ptr().cast();
    plain_status(unsafe { ng_platform_window_set_ime_text(handle, bytes, length, start, end) })
}

/// Lets the input method of `handle` compose, or keeps it out so keys type as they are.
pub(crate) fn set_allowed(handle: *mut c_void, allowed: bool) -> AureaResult<()> {
    plain_status(unsafe { ng_platform_window_set_ime_allowed(handle, c_int::from(allowed)) })
}

/// Drops the input method's composition in `handle`, for when the app has taken its text.
pub(crate) fn end_composition(handle: *mut c_void) -> AureaResult<()> {
    plain_status(unsafe { ng_platform_window_end_ime_composition(handle) })
}

fn offset(at: usize) -> AureaResult<c_int> {
    c_int::try_from(at).map_err(|_| AureaError::InvalidTextRange)
}

fn cursor_at(text: &str, cursor: c_int) -> Option<usize> {
    let cursor = usize::try_from(cursor).ok()?;
    text.is_char_boundary(cursor).then_some(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preedit_cursor_must_land_on_a_character() {
        assert_eq!(cursor_at("한글", -1), None);
        assert_eq!(cursor_at("한글", 0), Some(0));
        assert_eq!(cursor_at("한글", 3), Some(3));
        assert_eq!(cursor_at("한글", 6), Some(6));
        assert_eq!(cursor_at("한글", 1), None);
        assert_eq!(cursor_at("한글", 7), None);
    }
}
