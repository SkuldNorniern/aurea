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
/// [`WindowEvent::MonitorsChanged`](crate::WindowEvent::MonitorsChanged) is sent when they change.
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
    /// Its refresh rate in hertz, such as 60, 120 or 144; `None` when the system does not say.
    pub refresh_rate: Option<f32>,
    /// Whether it holds the taskbar or menu bar the system treats as the main one.
    pub primary: bool,
}

impl Monitor {
    /// The index the native calls take, or -1 when it does not fit.
    fn index(&self) -> c_int {
        c_int::try_from(self.id).unwrap_or(-1)
    }

    /// The connected monitors, in the system's order. Empty where the platform can not list them
    /// (mobile), before there is a display, or off the UI thread.
    pub fn all() -> Vec<Monitor> {
        if !ui_thread::allowed("Monitor::all") {
            return Vec::new();
        }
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
        let mut millihertz = 0;
        const NAME_CAP: c_int = 256;
        let mut name = [0 as c_char; 256];
        let flags = unsafe {
            ng_platform_monitor_get(
                index,
                rects.as_mut_ptr(),
                &mut scale,
                &mut millihertz,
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
            refresh_rate: hertz(millihertz),
            primary: flags & 1 != 0,
        })
    }
}

/// A native refresh rate; 0 is unknown.
#[allow(clippy::cast_precision_loss)]
pub(super) fn hertz(millihertz: c_int) -> Option<f32> {
    (millihertz > 0).then_some(millihertz as f32 / 1000.0)
}

pub(super) fn is_fullscreen(handle: *mut c_void) -> bool {
    unsafe { ng_platform_window_is_fullscreen(handle) == 1 }
}

impl Window {
    /// Fills the screen the window is on, without a frame, or gives the frame and the old place
    /// back. Where the system takes a moment (macOS animates into its own space), the window
    /// is not fullscreen yet when this returns; [`WindowEvent::FullscreenChanged`] comes later.
    /// Errors where there is no such mode (mobile), and on an X11 display with no window manager,
    /// which is what makes a window fullscreen there.
    ///
    /// [`WindowEvent::FullscreenChanged`]: crate::WindowEvent::FullscreenChanged
    pub fn set_fullscreen(&self, fullscreen: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_fullscreen");
        let result =
            unsafe { ng_platform_window_set_fullscreen(self.handle, c_int::from(fullscreen), -1) };
        status("Window::set_fullscreen", result)
    }

    /// Fills `monitor`, say the projector for a slide show while the app's other window stays on
    /// the laptop. Leave with `set_fullscreen(false)`: the window goes back to where it was.
    ///
    /// On X11 the window manager picks the monitor from the request, and one that ignores it
    /// fills the window's own: read [`Window::monitor`] once [`WindowEvent::FullscreenChanged`]
    /// came to see where the window is.
    ///
    /// [`WindowEvent::FullscreenChanged`]: crate::WindowEvent::FullscreenChanged
    ///
    /// ```rust,no_run
    /// use aurea::window::{Monitor, Window};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Slides", (800, 600))?;
    /// if let Some(projector) = Monitor::all().get(1) {
    ///     window.set_fullscreen_on(projector)?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_fullscreen_on(&self, monitor: &Monitor) -> AureaResult<()> {
        ui_thread::check("Window::set_fullscreen_on");
        let index = monitor.index();
        let result = unsafe { ng_platform_window_set_fullscreen(self.handle, 1, index) };
        status("Window::set_fullscreen_on", result)
    }

    /// Whether the window fills its screen now.
    pub fn is_fullscreen(&self) -> bool {
        is_fullscreen(self.handle)
    }

    /// Moves the window onto `monitor`, centered in its work area and no bigger than it. A
    /// fullscreen window fills that monitor instead.
    ///
    /// ```rust,no_run
    /// use aurea::window::{Monitor, Window};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Tools", (400, 300))?;
    /// if let Some(other) = Monitor::all().get(1) {
    ///     window.move_to_monitor(other)?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn move_to_monitor(&self, monitor: &Monitor) -> AureaResult<()> {
        ui_thread::check("Window::move_to_monitor");
        let index = monitor.index();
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

    /// Asks for fullscreen; false on an X server with no window manager, which has nobody to fill
    /// the monitor.
    fn enter(window: &Window) -> AureaResult<bool> {
        match window.set_fullscreen(true) {
            Err(error) if error.is_unsupported() => Ok(false),
            other => other.map(|()| true),
        }
    }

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

    // libtest is off the main thread, which Apple needs
    #[cfg(not(target_vendor = "apple"))]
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
        if cfg!(target_os = "macos") {
            // libtest is off the main thread; tests/macos_native.rs has this check
            eprintln!("skipped: macOS runs it in tests/macos_native.rs");
            return Ok(());
        }
        let window = Window::new("fullscreen", (420, 300))?;
        window.show();
        settle(&window, |w| w.size().width > 0);
        let before = window.size();
        assert!(!window.is_fullscreen());

        if !enter(&window)? {
            eprintln!("skipped: no window manager to make the window fullscreen");
            return Ok(());
        }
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
            let (width, height): (u32, u32) = w.size().into();
            (i64::from(width) - want.0).abs() <= 2 && (i64::from(height) - want.1).abs() <= 2
        }));
        let (width, height): (u32, u32) = window.size().into();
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

    /// Window manager behaviour on Linux; each test skips where the window manager does not take
    /// part (no fullscreen, a tiler that keeps its own sizes).
    #[cfg(target_os = "linux")]
    mod linux {
        use super::*;
        use crate::ffi::ng_platform_window_get_wayland_handle;
        use crate::window::WindowPlacement;
        use std::process::Command;
        use std::ptr::null_mut;

        fn is_on_wayland(window: &Window) -> bool {
            let (mut surface, mut display) = (null_mut(), null_mut());
            // SAFETY: the window is open, and both are written to.
            let found = unsafe {
                ng_platform_window_get_wayland_handle(window.handle, &mut surface, &mut display)
            };
            found != 0
        }

        fn pump(window: &Window, ms: u64) -> Vec<WindowEvent> {
            let mut events = Vec::new();
            let end = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < end {
                events.extend(window.poll_events());
                sleep(Duration::from_millis(10));
            }
            events
        }

        fn shown(title: &str) -> AureaResult<Window> {
            let window = Window::new(title, (420, 300))?;
            window.show();
            pump(&window, 800);
            Ok(window)
        }

        fn place(x: i32, y: i32, width: i32, height: i32, maximized: bool) -> WindowPlacement {
            WindowPlacement {
                x,
                y,
                width,
                height,
                maximized,
                minimized: false,
            }
        }

        fn near(a: (i32, i32), b: (i32, i32)) -> bool {
            (a.0 - b.0).abs() <= 3 && (a.1 - b.1).abs() <= 3
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_maximized_placement_keeps_the_place_to_go_back_to() -> AureaResult<()> {
            let window = shown("maximized place")?;
            window.set_placement(&place(500, 200, 420, 300, true))?;
            pump(&window, 1000);
            let got = window.placement()?;
            if !got.maximized {
                return Ok(()); // a window manager that keeps its own sizes
            }
            assert_eq!((got.x, got.y, got.width, got.height), (500, 200, 420, 300));
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn fullscreen_keeps_a_maximized_placement_maximized() -> AureaResult<()> {
            let window = shown("maximized fullscreen")?;
            window.set_placement(&place(500, 200, 420, 300, true))?;
            pump(&window, 1000);
            if !window.placement()?.maximized || !enter(&window)? {
                return Ok(());
            }
            settle(&window, Window::is_fullscreen);
            assert!(window.placement()?.maximized, "while fullscreen");
            window.set_fullscreen(false)?;
            settle(&window, |w| !w.is_fullscreen());
            pump(&window, 300);
            assert!(window.placement()?.maximized, "after leaving");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_maximized_window_moved_to_a_monitor_is_centered_there() -> AureaResult<()> {
            let window = shown("maximized move")?;
            window.set_placement(&place(100, 100, 420, 300, true))?;
            pump(&window, 1000);
            if !window.placement()?.maximized {
                return Ok(());
            }
            let monitor = window.monitor().expect("the window is on a monitor");
            window.move_to_monitor(&monitor)?;
            pump(&window, 1000);
            let area = monitor.work_area;
            let want = (
                area.x + (area.width - 420) / 2,
                area.y + (area.height - 300) / 2,
            );
            assert!(!window.placement()?.maximized);
            assert_eq!(window.size(), (420, 300));
            if is_on_wayland(&window) {
                // which tells no window where it is
                return Ok(());
            }
            assert!(
                near(window.position().into(), want),
                "{:?} not {want:?}",
                window.position()
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_placement_made_while_fullscreen_is_made_on_leaving() -> AureaResult<()> {
            let window = shown("placed fullscreen")?;
            if !enter(&window)? {
                return Ok(());
            }
            settle(&window, Window::is_fullscreen);
            window.set_placement(&place(500, 200, 480, 320, false))?;
            pump(&window, 500);
            assert!(window.is_fullscreen(), "the placement did not end it");
            let held = window.placement()?;
            assert_eq!((held.width, held.height), (480, 320));
            window.set_fullscreen(false)?;
            settle(&window, |w| !w.is_fullscreen() && w.size() == (480, 320));
            assert_eq!(window.size(), (480, 320));
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn leaving_fullscreen_on_a_monitor_gives_the_place_back() -> AureaResult<()> {
            let window = shown("fullscreen on")?;
            window.set_placement(&place(200, 150, 420, 300, false))?;
            pump(&window, 800);
            let before: (i32, i32) = window.position().into();
            let monitor = window.monitor().expect("the window is on a monitor");
            match window.set_fullscreen_on(&monitor) {
                Err(error) if error.is_unsupported() => return Ok(()),
                other => other?,
            }
            settle(&window, Window::is_fullscreen);
            window.set_fullscreen(false)?;
            settle(&window, |w| !w.is_fullscreen());
            pump(&window, 500);
            assert!(
                near(window.position().into(), before),
                "{:?} not {before:?}",
                window.position()
            );
            Ok(())
        }

        /// The first output's name in sway's list.
        fn sway_output() -> Option<String> {
            let out = Command::new("swaymsg")
                .args(["-t", "get_outputs", "-r"])
                .output()
                .ok()?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let rest = text.split("\"name\":").nth(1)?;
            Some(rest.split('"').nth(1)?.to_owned())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_monitor_that_gets_another_mode_is_told() -> AureaResult<()> {
            let (Some(output), Some(first)) = (sway_output(), Monitor::all().first().cloned())
            else {
                return Ok(());
            };
            let window = shown("monitor mode")?;
            let mode = |width: i32, height: i32| {
                let _ = Command::new("swaymsg")
                    .args(["output", &output, "resolution"])
                    .arg(format!("{width}x{height}"))
                    .output();
            };
            mode(first.rect.width - 80, first.rect.height - 80);
            let told = pump(&window, 1500)
                .iter()
                .filter(|event| matches!(event, WindowEvent::MonitorsChanged))
                .count();
            mode(first.rect.width, first.rect.height);
            pump(&window, 500);
            assert_eq!(told, 1, "one event for the new mode");
            Ok(())
        }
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
            let window = Window::new("fullscreen hidden", (420, 300))?;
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
            let window = Window::new("fullscreen placed", (420, 300))?;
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
            let window = Window::new("fullscreen minimized", (420, 300))?;
            window.show();
            settle(&window, |_| false);
            unsafe { ShowWindow(window.handle(), 6) };
            settle(&window, |_| false);
            assert_ne!(unsafe { IsIconic(window.handle()) }, 0);
            window.set_fullscreen(true)?;
            settle(&window, |w| w.size().width > 600);
            assert_eq!(unsafe { IsIconic(window.handle()) }, 0);
            assert!(window.size().width > 600, "{:?}", window.size());
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_maximized_window_is_maximized_again_after_fullscreen() -> AureaResult<()> {
            let window = Window::new("fullscreen maximized", (420, 300))?;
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
