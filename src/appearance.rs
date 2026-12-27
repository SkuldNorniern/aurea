//! What the user asked the system to look like: dark or light, less motion, double click speed.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::ffi::{ng_platform_double_click, ng_platform_prefers_dark, ng_platform_reduced_motion};
use crate::platform::ui_thread;

/// Whether the user asked the system for less motion: Windows' "animation effects", macOS' "reduce
/// motion", GTK's animation switch, iOS' "reduce motion", Android's animator scale at zero. False
/// off the UI thread.
pub fn is_motion_reduced() -> bool {
    ui_thread::allowed("is_motion_reduced") && unsafe { ng_platform_reduced_motion() != 0 }
}

/// The longest gap between two clicks that still make a double click, and the furthest the second
/// may land from the first in logical pixels. The system's setting, or 500 ms and 4 px where it
/// has none or off the UI thread.
pub fn double_click() -> (Duration, f32) {
    let mut ms = 500;
    let mut distance = 4.0;
    if ui_thread::allowed("double_click") {
        unsafe { ng_platform_double_click(&mut ms, &mut distance) };
    }
    (Duration::from_millis(u64::from(ms)), distance)
}

/// Whether the system appearance is dark, or `None` where Aurea cannot tell yet, or off the UI
/// thread. A change arrives as [`crate::WindowEvent::ThemeChanged`] on every window, and on iOS
/// and Android to the host's listeners.
pub fn prefers_dark() -> Option<bool> {
    if !ui_thread::allowed("prefers_dark") {
        return None;
    }
    match unsafe { ng_platform_prefers_dark() } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// The appearance last seen, to tell a change when the phone hosts ask.
static SEEN: Mutex<Option<bool>> = Mutex::new(None);

/// The appearance now, when it differs from when this was last asked; `None` the first time.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn dark_changed() -> Option<bool> {
    moved_on(
        prefers_dark(),
        &mut SEEN.lock().unwrap_or_else(PoisonError::into_inner),
    )
}

fn moved_on(now: Option<bool>, seen: &mut Option<bool>) -> Option<bool> {
    let now = now?;
    let before = seen.replace(now);
    before.is_some_and(|before| before != now).then_some(now)
}

#[cfg(test)]
mod tests {
    use super::moved_on;

    #[test]
    fn only_a_change_after_the_first_look_counts() {
        let mut seen = None;
        assert_eq!(moved_on(Some(false), &mut seen), None);
        assert_eq!(moved_on(Some(false), &mut seen), None);
        assert_eq!(moved_on(Some(true), &mut seen), Some(true));
        assert_eq!(
            moved_on(None, &mut seen),
            None,
            "an unknown look is no change"
        );
        assert_eq!(moved_on(Some(false), &mut seen), Some(false));
    }
}
