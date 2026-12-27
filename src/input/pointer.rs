//! What a touch host's pointer is, and when a finger counts as a press.

use std::sync::atomic::{AtomicBool, Ordering};

static PRESS_ON_HOLD: AtomicBool = AtomicBool::new(true);

/// Whether a finger held still presses after a moment, on iOS and Android: on by default, so a
/// button shows it is held. Off, a still finger waits for a lift, a move or the long press, so a
/// long press leaves no press to cancel, as a paint app wants.
///
/// ```
/// aurea::input::set_press_on_hold(false);
/// assert!(!aurea::input::is_press_on_hold());
/// aurea::input::set_press_on_hold(true);
/// assert!(aurea::input::is_press_on_hold());
/// ```
pub fn set_press_on_hold(on: bool) {
    PRESS_ON_HOLD.store(on, Ordering::Relaxed);
}

/// What [`set_press_on_hold`] last set.
pub fn is_press_on_hold() -> bool {
    PRESS_ON_HOLD.load(Ordering::Relaxed)
}

/// Whether the last pointer press came from a stylus. A check every host answers, so "pen draws,
/// finger pans" reads the same on iOS and Android. False on the desktop, where a pen is a
/// [`WindowEvent::Pen`](crate::WindowEvent::Pen) and the mouse stays the mouse.
pub fn is_pointer_pencil() -> bool {
    #[cfg(target_os = "ios")]
    return crate::ios::is_pointer_pencil();
    #[cfg(target_os = "android")]
    return crate::android::is_pointer_pencil();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    false
}
