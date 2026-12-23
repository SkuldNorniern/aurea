//! Touch mode: a desktop window that acts like a tablet, so an app tries its mobile layout and
//! gestures at a desk.
//!
//! The window reports a fixed scale factor and fake safe-area insets. The mouse is one finger: a
//! press, drag and release go through the same touch state machine the phones feed, so the UI
//! sees touch pointers, long presses, taps and no hover. Pens from a tablet stay pens.

use std::collections::HashMap;
use std::os::raw::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::ffi::ng_platform_window_set_scale_override;
use crate::platform::{Screen, screen, simulate_screen};
use crate::task::run_after;
use crate::window::push_window_event;
use crate::{Insets, WindowEvent};

#[cfg(not(feature = "touch"))]
mod off;
#[cfg(feature = "touch")]
mod on;

#[cfg(not(feature = "touch"))]
use off::Input;
#[cfg(feature = "touch")]
use on::Input;

/// How a window acts in touch mode; see [`Window::set_touch_mode`](crate::Window::set_touch_mode).
///
/// ```
/// use aurea::input::TouchMode;
/// use aurea::Insets;
///
/// let ipad = TouchMode::default();
/// assert_eq!(ipad.scale, 2.0);
/// assert_eq!(ipad.safe_area, [0.0, 24.0, 0.0, 20.0]);
/// let phone = TouchMode::default().scale(3.0).safe_area(Insets::new(0.0, 47.0, 0.0, 34.0));
/// assert_eq!(phone.scale, 3.0);
/// ```
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchMode {
    /// Device pixels per logical pixel the window reports, whatever its monitor says. Windows
    /// only; elsewhere the monitor's scale stays.
    pub scale: f32,
    /// The insets in logical pixels, as [`crate::platform::Screen::safe_area`].
    pub safe_area: Insets,
}

impl Default for TouchMode {
    /// An iPad held upright: scale 2, a 24 pixel status bar and a 20 pixel home indicator.
    fn default() -> Self {
        Self {
            scale: 2.0,
            safe_area: Insets::new(0.0, 24.0, 0.0, 20.0),
        }
    }
}

impl TouchMode {
    /// The default: an iPad held upright.
    pub fn new() -> Self {
        Self::default()
    }

    /// With the scale factor the window reports.
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Old name of [`scale`](Self::scale).
    #[deprecated(since = "0.2.0", note = "use `scale`")]
    pub fn with_scale(self, scale: f32) -> Self {
        self.scale(scale)
    }

    /// With the safe-area insets. `[left, top, right, bottom]` works too.
    pub fn safe_area(mut self, safe_area: impl Into<Insets>) -> Self {
        self.safe_area = safe_area.into();
        self
    }

    /// Old name of [`safe_area`](Self::safe_area).
    #[deprecated(since = "0.2.0", note = "use `safe_area`")]
    pub fn with_safe_area(self, safe_area: impl Into<Insets>) -> Self {
        self.safe_area(safe_area)
    }

    /// The scale kept to what a window can show.
    fn clamped(mut self) -> Self {
        self.scale = if self.scale.is_finite() {
            self.scale.clamp(1.0, 8.0)
        } else {
            2.0
        };
        let kept = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let Insets {
            left,
            top,
            right,
            bottom,
        } = self.safe_area;
        self.safe_area = Insets::new(kept(left), kept(top), kept(right), kept(bottom));
        self
    }
}

/// How long to wait before looking at a finger that stays still.
const SETTLE: Duration = Duration::from_millis(60);

struct Entry {
    mode: TouchMode,
    input: Input,
    /// A settle check is on its way.
    armed: bool,
}

static WINDOWS: Mutex<Option<HashMap<usize, Entry>>> = Mutex::new(None);
static COUNT: AtomicUsize = AtomicUsize::new(0);

fn with<R>(call: impl FnOnce(&mut HashMap<usize, Entry>) -> R) -> R {
    let mut guard = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
    let result = call(guard.get_or_insert_with(HashMap::new));
    COUNT.store(guard.as_ref().map_or(0, HashMap::len), Ordering::Relaxed);
    result
}

/// Whether any window is in touch mode.
pub(crate) fn any() -> bool {
    COUNT.load(Ordering::Relaxed) > 0
}

/// What `window` acts like, `None` when it is a plain desktop window.
pub(crate) fn get(window: *mut c_void) -> Option<TouchMode> {
    if !any() {
        return None;
    }
    with(|windows| windows.get(&(window as usize)).map(|entry| entry.mode))
}

/// Turns touch mode on for `window`, or off with `None`.
pub(crate) fn set(window: *mut c_void, mode: Option<TouchMode>) {
    let was = store(window, mode);
    native_scale(window, mode.map_or(0.0, |m| m.clamped().scale));
    match mode {
        Some(mode) => simulate_screen(Screen::safe(mode.clamped().safe_area)),
        None => clear_screen(was),
    }
}

/// Takes the fake insets of a mode that ended off the screen, unless something else set them since.
fn clear_screen(was: Option<TouchMode>) {
    if was.is_some_and(|was| screen().safe_area == was.safe_area) {
        simulate_screen(Screen::default());
    }
}

/// Keeps the mode for `window`, and what it was before.
fn store(window: *mut c_void, mode: Option<TouchMode>) -> Option<TouchMode> {
    with(|windows| {
        let key = window as usize;
        match mode {
            Some(mode) => {
                let mode = mode.clamped();
                let was = windows.get_mut(&key).map(|entry| {
                    let was = entry.mode;
                    entry.mode = mode;
                    was
                });
                if was.is_none() {
                    windows.insert(
                        key,
                        Entry {
                            mode,
                            input: Input::new(),
                            armed: false,
                        },
                    );
                }
                was
            }
            None => windows.remove(&key).map(|entry| entry.mode),
        }
    })
}

/// Forgets `window`, which the platform destroyed.
pub(crate) fn forget(window: *mut c_void) {
    if any() {
        clear_screen(store(window, None));
    }
}

/// Whether the pointer coming and going over `window` is left out, as no finger hovers.
pub(crate) fn hides_cursor(window: *mut c_void) -> bool {
    get(window).is_some()
}

/// What a mouse event on `window` amounts to: `None` when the window is a desktop one and the
/// event goes on as it is, else the touch events to send in its place, which may be none.
pub(crate) fn translate(window: *mut c_void, event: &WindowEvent) -> Option<Vec<WindowEvent>> {
    if !any() {
        return None;
    }
    let (events, arm) = with(|windows| {
        let entry = windows.get_mut(&(window as usize))?;
        let events = entry.input.mouse(event, Instant::now())?;
        let arm = entry.input.waiting() && !entry.armed;
        entry.armed |= arm;
        Some((events, arm))
    })?;
    if arm {
        settle_later(window as usize);
    }
    Some(events)
}

/// Checks the fingers that stayed still, soon; they become the mouse or a long press.
fn settle_later(window: usize) {
    run_after(SETTLE, move || {
        let (events, again) = with(|windows| {
            let Some(entry) = windows.get_mut(&window) else {
                return (Vec::new(), false);
            };
            let events = entry.input.tick(Instant::now());
            entry.armed = entry.input.waiting();
            (events, entry.armed)
        });
        for event in events {
            push_window_event(window as *mut c_void, event);
        }
        if again {
            settle_later(window);
        }
    });
}

/// Makes the platform report `scale` for `window`, 0 to follow the monitor again.
fn native_scale(window: *mut c_void, scale: f32) {
    // SAFETY: a window handle of this process, from the UI thread; others are refused.
    unsafe { ng_platform_window_set_scale_override(window, scale) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_is_kept_per_window_and_forgotten_with_it() {
        let (a, b) = (0x7A01 as *mut c_void, 0x7A02 as *mut c_void);
        let phone = TouchMode::new().scale(3.0);
        store(a, Some(phone));
        assert_eq!(get(a), Some(phone));
        assert_eq!(get(b), None);
        store(a, None);
        assert_eq!(get(a), None);
    }

    #[test]
    fn a_scale_and_insets_a_window_cannot_show_are_kept_to_what_it_can() {
        let mode = TouchMode::new()
            .scale(f32::NAN)
            .safe_area([-4.0, f32::INFINITY, 1.0, 2.0])
            .clamped();
        assert_eq!(mode.scale, 2.0);
        assert_eq!(mode.safe_area, [0.0, 0.0, 1.0, 2.0]);
        assert_eq!(TouchMode::new().scale(0.2).clamped().scale, 1.0);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_dpi_change_keeps_the_scale_touch_mode_set() {
        use crate::{Window, WindowEvent};
        use std::thread::sleep;
        use std::time::Duration;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, message: u32, wparam: usize, lparam: isize)
            -> isize;
        }
        const WM_DPICHANGED: u32 = 0x02E0;

        let window = Window::new("dpi change", (420, 300)).expect("window");
        window.show();
        window.set_touch_mode(Some(TouchMode::new().scale(2.0)));
        window.poll_events();
        // the rect Windows suggests for the new dpi
        let mut rect = [100i32, 100, 620, 460];
        unsafe {
            SendMessageW(
                window.handle(),
                WM_DPICHANGED,
                120 | (120 << 16),
                (&raw mut rect) as isize,
            );
        }
        sleep(Duration::from_millis(100));
        let events = window.poll_events();
        assert!(
            !events.iter().any(|event| matches!(
                event,
                WindowEvent::ScaleFactorChanged { scale_factor } if *scale_factor != 2.0
            )),
            "{events:?}"
        );
        assert_eq!(window.scale_factor(), 2.0);
    }
}
