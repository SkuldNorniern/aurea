//! What a focused password field asks of the input sources.

use std::os::raw::{c_int, c_void};

use crate::AureaResult;
use crate::ffi::ng_platform_window_set_password_input;
use crate::window::native::plain_status;

/// Which input sources may type into the focused field, for the native side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasswordInput {
    /// No password field has the keyboard.
    None = 0,
    /// A password field that keeps the person's input source.
    AnySource = 1,
    /// A password field that takes only Latin ones.
    Latin = 2,
}

/// Tells `window` whether a password field has the keyboard, and what it takes.
pub(crate) fn set_password_input(window: *mut c_void, input: PasswordInput) -> AureaResult<()> {
    plain_status(unsafe { ng_platform_window_set_password_input(window, input as c_int) })
}
