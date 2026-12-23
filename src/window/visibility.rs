//! Showing, hiding, focus, attention and occlusion.

use super::{Attention, Occlusion, Window};
use crate::AureaResult;
use crate::ffi::*;
use crate::platform::ui_thread;

impl Window {
    /// Whether the window has the keyboard focus.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// if window.is_focused() {
    ///     println!("Window is focused");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_focused(&self) -> bool {
        unsafe { ng_platform_window_is_focused(self.handle) != 0 }
    }

    /// How much of this window shows: other windows over it, minimized, off screen or on another
    /// virtual desktop. Windows measures the covered part; macOS tells only visible or covered,
    /// and Linux only shown or minimized.
    /// [`WindowEvent::OcclusionChanged`](crate::window::WindowEvent::OcclusionChanged) says when it
    /// changes.
    pub fn occlusion(&self) -> Occlusion {
        Occlusion::from_raw(unsafe { ng_platform_window_occlusion(self.handle) })
    }

    /// The refresh rate of the screen the window is on, in hertz, such as 60, 120 or 144; `None`
    /// when the system does not say.
    pub fn refresh_rate(&self) -> Option<f32> {
        let millihertz = unsafe { ng_platform_window_refresh_rate(self.handle) };
        (millihertz > 0).then(|| millihertz as f32 / 1000.0)
    }

    /// Asks the user to look at the window while it is in the background: Windows flashes its
    /// taskbar entry, macOS bounces the dock icon, Linux marks it urgent until it comes to the
    /// front. [`Attention::Critical`] keeps flashing or bouncing until then too. Nothing happens
    /// while the window is in front.
    ///
    /// ```rust,no_run
    /// use aurea::window::Attention;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", (800, 600))?;
    /// window.request_attention(Attention::Info)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn request_attention(&self, attention: impl Into<Attention>) -> AureaResult<()> {
        ui_thread::check("Window::request_attention");
        let critical = attention.into() == Attention::Critical;
        let result =
            unsafe { ng_platform_window_request_attention(self.handle, i32::from(critical)) };
        status("Window::request_attention", result)
    }

    /// Shows the window, if it is hidden.
    pub fn show(&self) {
        ui_thread::check("Window::show");
        unsafe {
            ng_platform_window_show(self.handle);
        }
    }

    /// Brings the window forward and gives it the keyboard, restoring it if minimized, such as for
    /// [`WindowEvent::OpenRequested`](crate::window::WindowEvent::OpenRequested). Windows may only
    /// flash it if the user is in another app.
    pub fn focus(&self) {
        ui_thread::check("Window::focus");
        unsafe {
            ng_platform_window_focus(self.handle);
        }
    }

    /// Hides the window. It is not destroyed, and [`Self::show`] brings it back.
    pub fn hide(&self) {
        ui_thread::check("Window::hide");
        unsafe {
            ng_platform_window_hide(self.handle);
        }
    }

    /// Whether the window is shown, as opposed to hidden with [`Self::hide`].
    pub fn is_visible(&self) -> bool {
        unsafe { ng_platform_window_is_visible(self.handle) != 0 }
    }
}

#[cfg(test)]
mod tests {

    #[cfg(all(test, windows))]
    mod win32 {
        use crate::window::Occlusion;
        use crate::{AureaResult, Window, WindowEvent};
        use std::os::raw::{c_int, c_void};
        use std::process::{self, Child, Command, Stdio};
        use std::ptr::null_mut;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        const SW_MINIMIZE: c_int = 6;
        const SW_RESTORE: c_int = 9;
        const SWP_NOSIZE: u32 = 0x0001;
        const SWP_NOMOVE: u32 = 0x0002;
        const SWP_NOZORDER: u32 = 0x0004;
        const SWP_NOACTIVATE: u32 = 0x0010;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn ShowWindow(hwnd: *mut c_void, cmd: c_int) -> i32;
            fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
            fn IsWindowVisible(hwnd: *mut c_void) -> i32;
            fn SetWindowPos(
                hwnd: *mut c_void,
                after: *mut c_void,
                x: i32,
                y: i32,
                w: i32,
                h: i32,
                flags: u32,
            ) -> i32;
        }

        unsafe extern "C" {
            fn ng_windows_occlusion_level(visible: i64, total: i64) -> c_int;
        }

        #[test]
        fn levels_split_at_a_thousandth() {
            let level = |visible, total| unsafe { ng_windows_occlusion_level(visible, total) };
            assert_eq!(level(1000, 1000), 0);
            assert_eq!(level(999, 1000), 0);
            assert_eq!(level(998, 1000), 1);
            assert_eq!(level(2, 1000), 1);
            assert_eq!(level(1, 1000), 2);
            assert_eq!(level(0, 0), 0, "an empty window is not hidden");
        }

        #[repr(C)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
            fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
            fn IsIconic(hwnd: *mut c_void) -> i32;
            fn GetWindowLongW(hwnd: *mut c_void, index: c_int) -> i32;
            fn GetClassNameW(hwnd: *mut c_void, name: *mut u16, len: c_int) -> c_int;
            fn GetWindowTextW(hwnd: *mut c_void, text: *mut u16, len: c_int) -> c_int;
        }

        #[link(name = "dwmapi")]
        unsafe extern "system" {
            fn DwmGetWindowAttribute(hwnd: *mut c_void, attr: u32, out: *mut u32, size: u32)
            -> i32;
        }

        fn rect_of(hwnd: *mut c_void) -> Rect {
            let mut r = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            unsafe { GetWindowRect(hwnd, &raw mut r) };
            r
        }

        fn topmost(hwnd: *mut c_void) -> bool {
            const GWL_EXSTYLE: c_int = -20;
            const WS_EX_TOPMOST: i32 = 0x8;
            unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST != 0 }
        }

        /// Visible, minimized and cloaked: each makes the window count as covered.
        fn shown_state(hwnd: *mut c_void) -> String {
            const DWMWA_CLOAKED: u32 = 14;
            let mut cloaked = 0u32;
            unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &raw mut cloaked, 4) };
            let (visible, iconic) = unsafe { (IsWindowVisible(hwnd), IsIconic(hwnd)) };
            format!("visible {visible} minimized {iconic} cloaked {cloaked}")
        }

        /// The visible windows above `window` that overlap it: class, title and rect.
        fn windows_above(window: &Window) -> String {
            const GW_HWNDPREV: u32 = 3;
            let own = rect_of(window.handle());
            let mut found = Vec::new();
            let mut at = unsafe { GetWindow(window.handle(), GW_HWNDPREV) };
            while !at.is_null() && found.len() < 8 {
                let r = rect_of(at);
                let overlaps = r.left < own.right
                    && own.left < r.right
                    && r.top < own.bottom
                    && own.top < r.bottom;
                if overlaps && unsafe { IsWindowVisible(at) } != 0 {
                    let mut class = [0u16; 64];
                    let mut title = [0u16; 64];
                    let c = unsafe { GetClassNameW(at, class.as_mut_ptr(), 64) };
                    let n = unsafe { GetWindowTextW(at, title.as_mut_ptr(), 64) };
                    found.push(format!(
                        "{}/{:?} {},{},{},{}",
                        String::from_utf16_lossy(&class[..usize::try_from(c).unwrap_or(0)]),
                        String::from_utf16_lossy(&title[..usize::try_from(n).unwrap_or(0)]),
                        r.left,
                        r.top,
                        r.right,
                        r.bottom
                    ));
                }
                at = unsafe { GetWindow(at, GW_HWNDPREV) };
            }
            found.join("; ")
        }

        /// Where `form` is and whether it sits above `window` in the z-order, for a failure to say.
        fn cover_state(form: *mut c_void, window: &Window) -> String {
            const GW_HWNDPREV: u32 = 3;
            let r = rect_of(form);
            let mut at = window.handle();
            let mut above = false;
            while !at.is_null() && !above {
                at = unsafe { GetWindow(at, GW_HWNDPREV) };
                above = at == form;
            }
            format!(
                "cover {},{},{},{} above {above}, window {}, over it: {}",
                r.left,
                r.top,
                r.right,
                r.bottom,
                shown_state(window.handle()),
                windows_above(window)
            )
        }

        /// Puts `window` above everything else open on the desktop, so the user's windows do not
        /// cover it.
        fn on_top(window: &Window) {
            raise(window.handle());
            let _ = window.poll_events();
        }

        /// Makes the window topmost.
        fn raise(hwnd: *mut c_void) {
            const HWND_TOPMOST: isize = -1;
            unsafe {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST as *mut c_void,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOMOVE,
                )
            };
        }

        /// Puts `window` right under `cover`: a topmost window of a process in the background can
        /// open under ours, and only our own window's place is ours to set.
        fn under(window: &Window, cover: *mut c_void) {
            unsafe {
                SetWindowPos(
                    window.handle(),
                    cover,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                )
            };
        }

        /// Another process with a window over ours, ended with this.
        struct Cover {
            child: Child,
            form: *mut c_void,
        }

        impl Drop for Cover {
            fn drop(&mut self) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }

        /// A topmost window of another process over `(x, y, w, h)` in screen pixels, until dropped,
        /// once it shows. A cold powershell can take many seconds to, more under load, so the wait
        /// for it is apart from the wait for the occlusion change.
        fn cover(window: &Window, x: i32, y: i32, w: i32, h: i32) -> Cover {
            static COVERS: AtomicU32 = AtomicU32::new(0);
            let title = format!(
                "aurea-cover-{}-{}",
                process::id(),
                COVERS.fetch_add(1, Ordering::Relaxed)
            );
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object Windows.Forms.Form;              $f.Text = '{title}'; $f.FormBorderStyle = 'None'; $f.StartPosition = 'Manual';              $f.TopMost = $true; $f.ShowInTaskbar = $false;              $f.Location = New-Object Drawing.Point({x},{y});              $f.Size = New-Object Drawing.Size({w},{h}); $f.ShowDialog()"
            );
            let child = Command::new("powershell")
                .args(["-NoProfile", "-Command", &script])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("powershell");
            let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
            let mut cover = Cover {
                child,
                form: null_mut(),
            };
            let end = Instant::now() + Duration::from_secs(60);
            loop {
                let form = unsafe { FindWindowW(null_mut(), wide.as_ptr()) };
                // found before ShowDialog shows it too, and topmost only once shown: a window put
                // under it before then drops out of the topmost band
                let shown = !form.is_null() && unsafe { IsWindowVisible(form) } != 0;
                if shown && !topmost(form) {
                    // TopMost does not always hold for a process in the background
                    raise(form);
                }
                if shown && topmost(form) {
                    cover.form = form;
                    return cover;
                }
                assert!(
                    Instant::now() < end,
                    "no cover in a minute: found {}, {}, topmost {}",
                    !form.is_null(),
                    shown_state(form),
                    topmost(form)
                );
                // a window that opens may message ours and wait for the answer
                let _ = window.poll_events();
                sleep(Duration::from_millis(50));
            }
        }

        /// Whether the lock screen has the input: its desktop is not the user's `Default` one.
        fn locked() -> bool {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> *mut c_void;
                fn GetUserObjectInformationW(
                    object: *mut c_void,
                    index: i32,
                    info: *mut u16,
                    length: u32,
                    needed: *mut u32,
                ) -> i32;
                fn CloseDesktop(desktop: *mut c_void) -> i32;
            }
            const UOI_NAME: i32 = 2;
            const DESKTOP_READOBJECTS: u32 = 0x0001;
            let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
            // the lock screen's desktop refuses a user process outright
            if desktop.is_null() {
                return true;
            }
            let mut name = [0u16; 64];
            let mut needed = 0;
            let read = unsafe {
                GetUserObjectInformationW(
                    desktop,
                    UOI_NAME,
                    name.as_mut_ptr(),
                    128,
                    &raw mut needed,
                )
            };
            unsafe { CloseDesktop(desktop) };
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            read != 0 && String::from_utf16_lossy(&name[..len]) != "Default"
        }

        /// The virtual screen: x, y, width and height.
        fn screen() -> [i32; 4] {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetSystemMetrics(index: c_int) -> c_int;
            }
            [76, 77, 78, 79].map(|i| unsafe { GetSystemMetrics(i) })
        }

        /// Polls until `window` says it changed to `want`, for up to 30 seconds.
        fn wait_for(window: &Window, want: Occlusion) -> bool {
            for _ in 0..600 {
                let heard = window.poll_events();
                if heard
                    .iter()
                    .any(|e| matches!(e, WindowEvent::OcclusionChanged(level) if *level == want))
                {
                    return true;
                }
                sleep(Duration::from_millis(50));
            }
            false
        }

        #[test]
        #[ignore = "creates native windows and a powershell window; run with --ignored"]
        fn another_apps_window_covers_part_then_all() -> AureaResult<()> {
            let window = Window::new("covered", (300, 200))?;
            window.show();
            let _ = window.poll_events();
            on_top(&window);
            let mut r = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            unsafe { GetWindowRect(window.handle(), &raw mut r) };
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            if locked() {
                eprintln!("skipped: the session is locked, other windows don't show");
                window.hide();
                return Ok(());
            }
            // another app's topmost window over this spot (an overlay, a capture tool) leaves
            // nothing to measure
            if window.occlusion() != Occlusion::Visible {
                eprintln!(
                    "skipped: the window starts {:?} at {},{},{},{}; another app is over it",
                    window.occlusion(),
                    r.left,
                    r.top,
                    r.right,
                    r.bottom
                );
                window.hide();
                return Ok(());
            }

            let half = cover(&window, r.left, r.top, w / 2, h);
            under(&window, half.form);
            let partly = wait_for(&window, Occlusion::PartlyCovered);
            let state = cover_state(half.form, &window);
            drop(half);
            // fails only in long unattended runs so far: say what the desktop looked like
            assert!(
                partly,
                "half covered: now {:?}, window {},{},{},{}, {state}, screen {:?}",
                window.occlusion(),
                r.left,
                r.top,
                r.right,
                r.bottom,
                screen()
            );

            let all = cover(&window, r.left - 20, r.top - 20, w + 40, h + 40);
            under(&window, all.form);
            let covered = wait_for(&window, Occlusion::Covered);
            drop(all);
            assert!(covered, "all covered");
            assert!(wait_for(&window, Occlusion::Visible), "uncovered again");
            // this app's own windows cover too: out of the way of the next test.
            window.hide();
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn minimized_and_off_screen_windows_are_covered() -> AureaResult<()> {
            let window = Window::new("occlusion", (300, 200))?;
            window.show();
            let _ = window.poll_events();
            on_top(&window);
            assert_eq!(window.occlusion(), Occlusion::Visible);

            unsafe { ShowWindow(window.handle(), SW_MINIMIZE) };
            let heard = window.poll_events();
            assert_eq!(window.occlusion(), Occlusion::Covered);
            assert!(
                heard
                    .iter()
                    .any(|e| matches!(e, WindowEvent::OcclusionChanged(Occlusion::Covered))),
                "{heard:?}"
            );

            unsafe { ShowWindow(window.handle(), SW_RESTORE) };
            let _ = window.poll_events();
            assert_eq!(window.occlusion(), Occlusion::Visible);

            unsafe {
                SetWindowPos(
                    window.handle(),
                    null_mut(),
                    -20000,
                    -20000,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER,
                )
            };
            assert_eq!(window.occlusion(), Occlusion::Covered);
            window.hide();
            Ok(())
        }
    }
}
