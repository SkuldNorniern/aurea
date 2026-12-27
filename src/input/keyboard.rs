//! Whether a real keyboard is there, and what it types.

use std::cell::Cell;
use std::os::raw::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::AureaResult;
#[cfg(target_os = "android")]
use crate::android;
use crate::ffi::{ng_platform_keyboard_state, ng_platform_window_set_password_input};
#[cfg(target_os = "ios")]
use crate::ios;
use crate::platform::is_touch;
use crate::registry::window::push_event_to_all_windows;
#[cfg(any(test, target_os = "ios", target_os = "android"))]
use crate::render::Rect;
use crate::window::native::plain_status;
use crate::window::{KeyboardState, WindowEvent};

thread_local! {
    /// What windows were last told, on the UI thread.
    static TOLD: Cell<Option<KeyboardState>> = const { Cell::new(None) };
}

/// What the keyboard types now.
pub(crate) fn state() -> KeyboardState {
    let bits = unsafe { ng_platform_keyboard_state() };
    let mut state = KeyboardState::default();
    state.caps_lock = bits & 0b01 != 0;
    state.non_latin_input = bits & 0b10 != 0;
    state
}

/// The native side saw something that may change [`state`]: windows hear only of real changes.
pub(crate) fn changed() {
    let now = state();
    if TOLD.replace(Some(now)) != Some(now) {
        push_event_to_all_windows(WindowEvent::KeyboardChanged(now));
    }
}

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

static CONNECTED: AtomicBool = AtomicBool::new(!is_touch());

/// Whether a hardware keyboard is connected. Tracked on iOS and Android, where
/// [`WindowEvent::KeyboardConnected`](crate::WindowEvent::KeyboardConnected) says when it changes;
/// always true on the desktop.
pub fn is_keyboard_connected() -> bool {
    CONNECTED.load(Ordering::Acquire)
}

/// The old name of [`is_keyboard_connected`].
#[deprecated(since = "0.2.0", note = "use `is_keyboard_connected`")]
pub fn keyboard_connected() -> bool {
    is_keyboard_connected()
}

/// How much of the safe area the on-screen keyboard covers from the bottom, in logical pixels:
/// none on the desktop.
pub fn keyboard_height() -> f32 {
    #[cfg(target_os = "ios")]
    return ios::keyboard_height();
    #[cfg(target_os = "android")]
    return android::keyboard_height();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    0.0
}

static FOLLOWS: AtomicBool = AtomicBool::new(true);

/// Whether the on-screen keyboard rises for a focused text field and falls when focus leaves, on
/// iOS and Android: on by default. Off leaves it to the app, which calls `ios::show_keyboard` or
/// `android::show_keyboard` itself.
pub fn set_keyboard_follows_focus(on: bool) {
    FOLLOWS.store(on, Ordering::Relaxed);
}

/// What a frame should tell the on-screen keyboard, each thing only when it changed.
#[cfg(any(test, target_os = "ios", target_os = "android"))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct KeyboardAsk {
    pub show: Option<bool>,
    pub area: Option<Rect>,
}

/// What the keyboard was last told.
#[cfg(any(test, target_os = "ios", target_os = "android"))]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct KeyboardFocus {
    shown: bool,
    area: Option<Rect>,
}

#[cfg(any(test, target_os = "ios", target_os = "android"))]
impl KeyboardFocus {
    /// What to do after a frame that left `wanted` true when a text field has focus, with its
    /// caret at `caret`.
    pub(crate) fn sync(&mut self, wanted: bool, caret: Option<Rect>) -> KeyboardAsk {
        if !FOLLOWS.load(Ordering::Relaxed) {
            return KeyboardAsk::default();
        }
        let mut ask = KeyboardAsk::default();
        if wanted != self.shown {
            self.shown = wanted;
            ask.show = Some(wanted);
        }
        if !wanted {
            self.area = None;
        } else if caret.is_some() && caret != self.area {
            self.area = caret;
            ask.area = caret;
        }
        ask
    }
}

/// Notes what the host found; true when that is news.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn set_keyboard_connected(connected: bool) -> bool {
    CONNECTED.swap(connected, Ordering::AcqRel) != connected
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;

    #[test]
    fn it_is_told_only_what_changed() {
        let caret = Rect::new(4.0, 8.0, 2.0, 16.0);
        let moved = Rect::new(4.0, 40.0, 2.0, 16.0);
        let mut focus = KeyboardFocus::default();
        assert_eq!(focus.sync(false, None), KeyboardAsk::default());
        let first = focus.sync(true, Some(caret));
        assert_eq!((first.show, first.area), (Some(true), Some(caret)));
        assert_eq!(focus.sync(true, Some(caret)), KeyboardAsk::default());
        assert_eq!(focus.sync(true, Some(moved)).area, Some(moved));
        assert_eq!(focus.sync(false, Some(moved)).show, Some(false));
        assert_eq!(focus.sync(false, Some(moved)), KeyboardAsk::default());
        let again = focus.sync(true, Some(moved));
        assert_eq!((again.show, again.area), (Some(true), Some(moved)));
    }
}
