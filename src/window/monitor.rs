//! Monitors, and a window filling one.

use super::Window;
use crate::AureaResult;
use crate::ffi::*;
use crate::platform::ui_thread;
use std::os::raw::{c_char, c_int, c_void};

/// A rectangle on the desktop, in the platform's screen units (pixels on Windows, points on macOS,
/// GTK's logical pixels on Linux), the units of [`WindowEvent::Moved`](crate::WindowEvent::Moved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ScreenRect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
}

impl ScreenRect {
    fn from_raw(raw: &[c_int]) -> Self {
        Self {
            x: raw[0],
            y: raw[1],
            width: raw[2],
            height: raw[3],
        }
    }
}

/// A connected monitor, as it was when listed. [`Monitor::all`] gives a fresh list; a
/// [`WindowEvent::MonitorsChanged`](crate::WindowEvent::MonitorsChanged) says to ask again.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Monitor {
    /// Its place in the list it came from; the monitor a window call names.
    pub id: u32,
    /// The system's name for it, where there is one.
    pub name: Option<String>,
    /// All of its area.
    pub rect: ScreenRect,
    /// The part apps use: the rect less the taskbar, dock or menu bar.
    pub work_area: ScreenRect,
    /// Physical pixels a screen unit takes on it.
    pub scale_factor: f32,
    /// Whether it holds the taskbar or menu bar the system treats as the main one.
    pub primary: bool,
}

impl Monitor {
    /// The connected monitors, in the system's order. Empty where the platform can not list them
    /// (mobile) or before there is a display.
    pub fn all() -> Vec<Monitor> {
        let count = unsafe { ng_platform_monitor_count() };
        (0..count.max(0)).filter_map(Self::get).collect()
    }

    /// The primary monitor.
    pub fn primary() -> Option<Monitor> {
        Self::all().into_iter().find(|monitor| monitor.primary)
    }

    fn get(index: c_int) -> Option<Monitor> {
        let mut rects = [0; 8];
        let mut scale = 1.0_f32;
        const NAME_CAP: c_int = 256;
        let mut name = [0 as c_char; 256];
        let flags = unsafe {
            ng_platform_monitor_get(
                index,
                rects.as_mut_ptr(),
                &mut scale,
                name.as_mut_ptr(),
                NAME_CAP,
            )
        };
        if flags < 0 {
            return None;
        }
        let bytes: Vec<u8> = name
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c.to_ne_bytes()[0])
            .collect();
        let name = String::from_utf8_lossy(&bytes).into_owned();
        Some(Monitor {
            id: u32::try_from(index).ok()?,
            name: (!name.is_empty()).then_some(name),
            rect: ScreenRect::from_raw(&rects[..4]),
            work_area: ScreenRect::from_raw(&rects[4..]),
            scale_factor: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
            primary: flags & 1 != 0,
        })
    }
}

pub(super) fn is_fullscreen(handle: *mut c_void) -> bool {
    unsafe { ng_platform_window_is_fullscreen(handle) == 1 }
}

impl Window {
    /// Fills the screen the window is on, without a frame, or gives the frame and the old place
    /// back. Where the system takes a moment (macOS animates into its own space), the window
    /// is not fullscreen yet when this returns; [`WindowEvent::FullscreenChanged`] says when.
    /// Errors where there is no such mode (mobile).
    ///
    /// [`WindowEvent::FullscreenChanged`]: WindowEvent::FullscreenChanged
    pub fn set_fullscreen(&self, fullscreen: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_fullscreen");
        let result =
            unsafe { ng_platform_window_set_fullscreen(self.handle, c_int::from(fullscreen), -1) };
        status("Window::set_fullscreen", result)
    }

    /// Fills `monitor`, say the projector for a slide show while the app's other window stays on
    /// the laptop. Leave with `set_fullscreen(false)`: the window goes back to where it was.
    pub fn set_fullscreen_on(&self, monitor: &Monitor) -> AureaResult<()> {
        ui_thread::check("Window::set_fullscreen_on");
        let index = c_int::try_from(monitor.id).unwrap_or(-1);
        let result = unsafe { ng_platform_window_set_fullscreen(self.handle, 1, index) };
        status("Window::set_fullscreen_on", result)
    }

    /// Whether the window fills its screen now.
    pub fn is_fullscreen(&self) -> bool {
        is_fullscreen(self.handle)
    }

    /// Moves the window onto `monitor`, centered in its work area and no bigger than it. A
    /// fullscreen window fills that monitor instead.
    pub fn move_to_monitor(&self, monitor: &Monitor) -> AureaResult<()> {
        ui_thread::check("Window::move_to_monitor");
        let index = c_int::try_from(monitor.id).unwrap_or(-1);
        let result = unsafe { ng_platform_window_move_to_monitor(self.handle, index) };
        status("Window::move_to_monitor", result)
    }

    /// The monitor most of the window is on.
    pub fn monitor(&self) -> Option<Monitor> {
        let index = unsafe { ng_platform_window_monitor(self.handle) };
        if index < 0 { None } else { Monitor::get(index) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WindowEvent;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    /// Pumps events until `until` holds or 5 seconds pass; returns what came.
    fn settle(window: &Window, until: impl Fn(&Window) -> bool) -> Vec<WindowEvent> {
        let mut events = Vec::new();
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && !until(window) {
            events.extend(window.poll_events());
            sleep(Duration::from_millis(20));
        }
        events.extend(window.poll_events());
        events
    }

    #[test]
    fn monitor_rects_hold_their_work_area() {
        for monitor in Monitor::all() {
            let (r, w) = (monitor.rect, monitor.work_area);
            assert!(r.width > 0 && r.height > 0, "{monitor:?}");
            assert!(w.x >= r.x && w.y >= r.y, "{monitor:?}");
            assert!(w.x + w.width <= r.x + r.width, "{monitor:?}");
            assert!(w.y + w.height <= r.y + r.height, "{monitor:?}");
        }
    }

    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    #[allow(clippy::cast_possible_truncation)]
    fn fullscreen_fills_the_monitor_and_leaving_gives_the_size_back() -> AureaResult<()> {
        let window = Window::new("fullscreen", 420, 300)?;
        window.show();
        settle(&window, |w| w.size().0 > 0);
        let before = window.size();
        assert!(!window.is_fullscreen());

        window.set_fullscreen(true)?;
        let mut events = settle(&window, Window::is_fullscreen);
        assert!(window.is_fullscreen());
        let monitor = window.monitor().expect("the window is on a monitor");
        // the content size is in logical pixels; Windows lists monitors in physical ones
        let unit = if cfg!(windows) {
            monitor.scale_factor
        } else {
            1.0
        };
        let logical = |edge: i32| (f64::from(edge) / f64::from(unit)).round() as i64;
        let want = (logical(monitor.rect.width), logical(monitor.rect.height));
        events.extend(settle(&window, |w| {
            let (width, height) = w.size();
            (i64::from(width) - want.0).abs() <= 2 && (i64::from(height) - want.1).abs() <= 2
        }));
        let (width, height) = window.size();
        assert!(
            (i64::from(width) - want.0).abs() <= 2,
            "{width} wide, want {}",
            want.0
        );
        assert!(
            (i64::from(height) - want.1).abs() <= 2,
            "{height} high, want {}",
            want.1
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WindowEvent::FullscreenChanged(true)))
        );

        window.set_fullscreen(false)?;
        let events = settle(&window, |w| !w.is_fullscreen() && w.size() == before);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WindowEvent::FullscreenChanged(false)))
        );
        assert!(!window.is_fullscreen());
        assert_eq!(window.size(), before);
        Ok(())
    }

    #[cfg(windows)]
    mod win32 {
        use super::*;
        use std::ffi::c_void;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsWindowVisible(hwnd: *mut c_void) -> i32;
            fn IsIconic(hwnd: *mut c_void) -> i32;
            fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        }

        fn visible(window: &Window) -> bool {
            unsafe { IsWindowVisible(window.handle()) != 0 }
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_window_hidden_on_entering_is_shown_when_shown_and_stays_after_leaving()
        -> AureaResult<()> {
            let window = Window::new("fullscreen hidden", 420, 300)?;
            window.hide();
            settle(&window, |_| false);
            window.set_fullscreen(true)?;
            window.show();
            settle(&window, |_| false);
            assert!(visible(&window));
            window.set_fullscreen(false)?;
            settle(&window, |_| false);
            assert!(visible(&window), "leaving hid a shown window");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_placement_set_while_hidden_and_fullscreen_does_not_show_the_window() -> AureaResult<()>
        {
            let window = Window::new("fullscreen placed", 420, 300)?;
            let placement = window.placement()?;
            window.hide();
            settle(&window, |_| false);
            window.set_fullscreen(true)?;
            window.set_placement(&placement)?;
            window.set_fullscreen(false)?;
            settle(&window, |_| false);
            assert!(!visible(&window), "leaving showed a hidden window");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_minimized_window_comes_up_fullscreen() -> AureaResult<()> {
            let window = Window::new("fullscreen minimized", 420, 300)?;
            window.show();
            settle(&window, |_| false);
            unsafe { ShowWindow(window.handle(), 6) };
            settle(&window, |_| false);
            assert_ne!(unsafe { IsIconic(window.handle()) }, 0);
            window.set_fullscreen(true)?;
            settle(&window, |w| w.size().0 > 600);
            assert_eq!(unsafe { IsIconic(window.handle()) }, 0);
            assert!(window.size().0 > 600, "{:?}", window.size());
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_maximized_window_is_maximized_again_after_fullscreen() -> AureaResult<()> {
            let window = Window::new("fullscreen maximized", 420, 300)?;
            window.show();
            settle(&window, |_| false);
            unsafe { ShowWindow(window.handle(), 3) };
            settle(&window, |_| false);
            assert!(window.placement()?.maximized);
            window.set_fullscreen(true)?;
            settle(&window, |_| false);
            window.set_fullscreen(false)?;
            settle(&window, |_| false);
            assert!(window.placement()?.maximized);
            assert!(visible(&window));
            Ok(())
        }
    }
}
