//! Where a window sits, saved and put back.

use super::{Window, WindowPlacement};
use crate::AureaResult;
use crate::ffi::*;
use crate::platform::ui_thread;
#[cfg(feature = "ui-core")]
use crate::render::Point;
use std::os::raw::c_int;
#[cfg(feature = "ui-core")]
use std::os::raw::c_void;

/// The app's window under the pointer, and where the pointer is in its content. On Wayland the one
/// that holds the pointer, wherever it is.
#[cfg(feature = "ui-core")]
pub(crate) fn under_pointer() -> Option<(*mut c_void, Point)> {
    let (mut x, mut y) = (0.0, 0.0);
    let window = unsafe { ng_platform_window_under_pointer(&raw mut x, &raw mut y) };
    #[allow(clippy::cast_possible_truncation)]
    let at = Point::new(x as f32, y as f32);
    (!window.is_null()).then_some((window, at))
}

impl Window {
    /// Where the window sits, for [`Window::set_placement`] on the next start. A maximized or
    /// full screen window gives the rect it had before, on every platform.
    pub fn placement(&self) -> AureaResult<WindowPlacement> {
        const MAXIMIZED: c_int = 1;
        const MINIMIZED: c_int = 2;
        let mut rect = [0; 4];
        let state = unsafe { ng_platform_window_get_placement(self.handle, rect.as_mut_ptr()) };
        status("Window::placement", state)?;
        let [x, y, width, height] = rect;
        Ok(WindowPlacement {
            x,
            y,
            width,
            height,
            maximized: state & MAXIMIZED != 0,
            minimized: state & MINIMIZED != 0,
        })
    }

    /// Puts the window where `placement` says, moved onto a screen if that one is gone, and
    /// maximizes it when it was. Its size wins over the size a canvas in it was made with. A
    /// hidden window stays hidden until [`Window::show`].
    pub fn set_placement(&self, placement: &WindowPlacement) -> AureaResult<()> {
        ui_thread::check("Window::set_placement");
        let rect = [placement.x, placement.y, placement.width, placement.height];
        let maximized = i32::from(placement.maximized);
        let result =
            unsafe { ng_platform_window_set_placement(self.handle, rect.as_ptr(), maximized) };
        status("Window::set_placement", result)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(all(test, windows))]
    mod win32 {
        use super::super::*;
        use std::os::raw::c_void;

        unsafe extern "system" {
            fn IsZoomed(hwnd: *mut c_void) -> i32;
            fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn placement_comes_back_and_a_hidden_window_maximizes_when_shown() -> AureaResult<()> {
            const SW_RESTORE: i32 = 9;
            let window = Window::new("placed", (300, 200))?;
            window.hide();
            let want = WindowPlacement {
                x: 120,
                y: 140,
                width: 420,
                height: 330,
                maximized: true,
                minimized: false,
            };
            window.set_placement(&want)?;
            assert!(!window.is_visible(), "stays hidden");
            assert_eq!(window.placement()?, want);
            window.show();
            let _ = window.poll_events();
            assert_ne!(unsafe { IsZoomed(window.handle()) }, 0, "maximized on show");
            assert_eq!(window.placement()?, want, "the restored rect is kept");
            unsafe { ShowWindow(window.handle(), SW_RESTORE) };
            let _ = window.poll_events();
            let restored = window.placement()?;
            assert!(!restored.maximized);
            assert_eq!((restored.x, restored.y), (120, 140));
            assert_eq!((restored.width, restored.height), (420, 330));

            // a monitor that is gone: Windows brings it back on screen
            window.set_placement(&WindowPlacement {
                x: -40_000,
                y: -40_000,
                maximized: false,
                ..want
            })?;
            let back = window.placement()?;
            assert!(back.x > -10_000 && back.y > -10_000, "{back:?}");
            window.hide();
            Ok(())
        }
    }
}
