//! Sheets: a window attached to a parent and shown over it.

use super::{Window, WindowType, native};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use crate::ffi::ng_platform_create_sheet;
use crate::{AureaResult, Size};
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use std::ptr::null_mut;
use std::{ffi::CString, os::raw::c_void};

impl Window {
    /// A sheet over `parent`, shown centred on it. It stays above the parent, has no taskbar
    /// entry, and while it is shown the parent takes no input; closing the sheet gives the parent
    /// its input back and brings it forward. When the app closes the parent with
    /// [`Window::close`], the sheet goes with it and gets
    /// [`WindowEvent::Closed`](crate::WindowEvent::Closed), as the parent does.
    ///
    /// On macOS it is a document-modal sheet that slides from the parent's title bar. Windows,
    /// macOS and Linux only; other platforms return
    /// [`AureaError::Unsupported`](crate::AureaError::Unsupported).
    pub fn sheet(parent: &Self, title: &str, size: impl Into<Size<u32>>) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        let (width, height) = (native::to_native_dim(width), native::to_native_dim(height));
        Self::create(title, width, height, WindowType::Sheet, Some(parent))
    }
}

/// The native sheet over `parent`. `create` refuses a parent on the other platforms, so the
/// symbol is only linked where it exists.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) fn native_sheet(
    parent: *mut c_void,
    title: &CString,
    width: i32,
    height: i32,
) -> *mut c_void {
    unsafe { ng_platform_create_sheet(parent, title.as_ptr(), width, height) }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn native_sheet(
    _parent: *mut c_void,
    _title: &CString,
    _width: i32,
    _height: i32,
) -> *mut c_void {
    null_mut()
}

#[cfg(test)]
mod tests {

    #[cfg(all(test, windows))]
    mod win32 {
        // A sheet is owned by its parent, centred on it, and blocks only that parent while shown.

        use crate::{AureaResult, Window};
        use std::os::raw::c_void;

        const GWL_EXSTYLE: i32 = -20;
        const GW_OWNER: u32 = 4;
        const WS_EX_APPWINDOW: u32 = 0x0004_0000;

        #[repr(C)]
        #[derive(Default)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindow(hwnd: *mut c_void, relation: u32) -> *mut c_void;
            fn IsWindowEnabled(hwnd: *mut c_void) -> i32;
            fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
            fn GetWindowLongA(hwnd: *mut c_void, index: i32) -> i32;
        }

        fn enabled(handle: *mut c_void) -> bool {
            unsafe { IsWindowEnabled(handle) != 0 }
        }

        fn rect_of(handle: *mut c_void) -> Rect {
            let mut rect = Rect::default();
            unsafe { GetWindowRect(handle, &mut rect) };
            rect
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_sheet_belongs_to_its_parent_and_blocks_only_it() -> AureaResult<()> {
            let parent = Window::new("parent", (400, 300))?;
            parent.show();
            let other = Window::new("other", (200, 150))?;
            other.show();

            let sheet = Window::sheet(&parent, "sheet", (200, 120))?;
            assert_eq!(
                unsafe { GetWindow(sheet.handle(), GW_OWNER) },
                parent.handle(),
                "the parent owns the sheet"
            );
            assert!(!enabled(parent.handle()), "the parent takes no input");
            assert!(enabled(other.handle()), "an unrelated window stays usable");

            let (p, s) = (rect_of(parent.handle()), rect_of(sheet.handle()));
            let centre = |r: &Rect| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let ((px, py), (sx, sy)) = (centre(&p), centre(&s));
            assert!(
                (px - sx).abs() <= 1 && (py - sy).abs() <= 1,
                "centred on the parent: {:?} vs {:?}",
                (px, py),
                (sx, sy)
            );

            let ex = unsafe { GetWindowLongA(sheet.handle(), GWL_EXSTYLE) }.cast_unsigned();
            assert_eq!(ex & WS_EX_APPWINDOW, 0, "no taskbar entry");

            sheet.hide();
            assert!(
                enabled(parent.handle()),
                "hiding the sheet re-enables the parent"
            );
            sheet.show();
            assert!(
                !enabled(parent.handle()),
                "showing it again blocks the parent"
            );

            drop(sheet);
            assert!(
                enabled(parent.handle()),
                "closing the sheet re-enables the parent"
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn the_parent_stays_blocked_while_another_sheet_is_shown() -> AureaResult<()> {
            let parent = Window::new("parent", (400, 300))?;
            parent.show();
            let first = Window::sheet(&parent, "first", (200, 120))?;
            let second = Window::sheet(&parent, "second", (200, 120))?;

            first.hide();
            assert!(
                !enabled(parent.handle()),
                "the second sheet still blocks the parent"
            );
            second.hide();
            assert!(enabled(parent.handle()), "no sheet blocks the parent");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_sheet_can_be_dropped_after_its_parent() -> AureaResult<()> {
            let parent = Window::new("parent", (400, 300))?;
            parent.show();
            let sheet = Window::sheet(&parent, "sheet", (200, 120))?;
            let blocked = Window::sheet(&parent, "blocked", (200, 120))?;
            drop(parent);
            drop(blocked);
            drop(sheet);
            Ok(())
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    mod gtk {
        // A sheet is a modal dialog over its parent, grouped with it, and closing it gives the
        // parent back.

        use crate::lifecycle::LifecycleEvent;
        use crate::{AureaResult, Window};
        use std::env;
        use std::os::raw::{c_char, c_int, c_void};
        use std::ptr::null_mut;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        const GDK_WINDOW_TYPE_HINT_DIALOG: c_int = 1;

        unsafe extern "C" {
            fn gtk_window_get_transient_for(window: *mut c_void) -> *mut c_void;
            fn gtk_window_get_modal(window: *mut c_void) -> c_int;
            fn gtk_window_get_type_hint(window: *mut c_void) -> c_int;
            fn gtk_window_get_skip_taskbar_hint(window: *mut c_void) -> c_int;
            fn gtk_window_get_group(window: *mut c_void) -> *mut c_void;
            fn gtk_window_group_get_current_grab(group: *mut c_void) -> *mut c_void;
            fn gtk_window_get_position(window: *mut c_void, x: *mut c_int, y: *mut c_int);
            fn gtk_window_get_size(window: *mut c_void, width: *mut c_int, height: *mut c_int);
            fn gdk_display_get_default() -> *mut c_void;
            fn g_type_from_name(name: *const c_char) -> usize;
            fn g_type_check_instance_is_a(instance: *mut c_void, iface_type: usize) -> c_int;
        }

        /// Whether GDK runs on X11. Wayland reports window positions as 0,0.
        fn on_x11() -> bool {
            unsafe {
                let display = gdk_display_get_default();
                let x11 = g_type_from_name(c"GdkX11Display".as_ptr());
                !display.is_null() && x11 != 0 && g_type_check_instance_is_a(display, x11) != 0
            }
        }

        fn position(window: *mut c_void) -> (i32, i32) {
            let (mut x, mut y) = (0, 0);
            unsafe { gtk_window_get_position(window, &mut x, &mut y) };
            (x, y)
        }

        fn origin_and_size(window: *mut c_void) -> ((i32, i32), (i32, i32)) {
            let (mut w, mut h) = (0, 0);
            let (x, y) = position(window);
            unsafe { gtk_window_get_size(window, &mut w, &mut h) };
            ((x + w / 2, y + h / 2), (w, h))
        }

        /// Polls until the window's position holds still, or two seconds pass.
        fn settle(polled: &[&Window], window: *mut c_void) {
            let until = Instant::now() + Duration::from_secs(2);
            let (mut last, mut still) = (None, 0);
            while Instant::now() < until && still < 3 {
                for w in polled {
                    let _ = w.poll_events();
                }
                let now = position(window);
                still = if last == Some(now) { still + 1 } else { 0 };
                last = Some(now);
                sleep(Duration::from_millis(50));
            }
        }

        /// Waits for the parent's first move or resize, which is the window manager placing it, and
        /// then for its position to hold still. Two seconds at most for the move.
        fn place_parent(parent: &Window) {
            let placed = Arc::new(AtomicBool::new(false));
            let seen = Arc::clone(&placed);
            parent.on_lifecycle_event(move |event| {
                if matches!(
                    event,
                    LifecycleEvent::WindowMoved | LifecycleEvent::WindowResized
                ) {
                    seen.store(true, Ordering::SeqCst);
                }
            });
            let until = Instant::now() + Duration::from_secs(2);
            while !placed.load(Ordering::SeqCst) && Instant::now() < until {
                let _ = parent.poll_events();
                sleep(Duration::from_millis(10));
            }
            settle(&[parent], parent.handle());
        }

        fn assert_centred(parent: &Window, sheet: &Window, p: *mut c_void, s: *mut c_void) {
            settle(&[parent, sheet], s);
            let ((pcx, pcy), _) = origin_and_size(p);
            let ((scx, scy), _) = origin_and_size(s);
            assert!(
                (pcx - scx).abs() <= 2 && (pcy - scy).abs() <= 2,
                "centred on the parent: ({pcx}, {pcy}) vs ({scx}, {scy})"
            );
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_sheet_is_a_modal_dialog_over_its_parent() -> AureaResult<()> {
            let parent = Window::new("parent", (400, 300))?;
            parent.show();
            let other = Window::new("other", (200, 150))?;
            other.show();

            place_parent(&parent);
            let sheet = Window::sheet(&parent, "sheet", (200, 120))?;
            let _ = parent.poll_events();

            let (p, s, o) = (parent.handle(), sheet.handle(), other.handle());
            unsafe {
                assert_eq!(
                    gtk_window_get_transient_for(s),
                    p,
                    "the sheet is over the parent"
                );
                assert_ne!(gtk_window_get_modal(s), 0, "the sheet is modal");
                assert_eq!(gtk_window_get_type_hint(s), GDK_WINDOW_TYPE_HINT_DIALOG);
                assert_ne!(gtk_window_get_skip_taskbar_hint(s), 0, "no taskbar entry");

                let group = gtk_window_get_group(s);
                assert_eq!(
                    group,
                    gtk_window_get_group(p),
                    "the parent shares the sheet's group"
                );
                assert_ne!(
                    gtk_window_get_group(o),
                    group,
                    "an unrelated window is not blocked"
                );
                assert_eq!(
                    gtk_window_group_get_current_grab(group),
                    s,
                    "the sheet holds the grab"
                );

                // Wayland reports 0,0 for every position, and a tiling WM like sway places dialogs
                // itself, so only a plain X11 session checks centring.
                if on_x11() && env::var_os("SWAYSOCK").is_none() {
                    assert_centred(&parent, &sheet, p, s);
                }

                sheet.hide();
                let _ = parent.poll_events();
                assert_ne!(
                    gtk_window_group_get_current_grab(group),
                    s,
                    "closing the sheet releases the grab"
                );
            }
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_sheet_opened_as_its_parent_shows_follows_where_the_parent_is_placed() -> AureaResult<()>
        {
            if !on_x11() || env::var_os("SWAYSOCK").is_some() {
                return Ok(());
            }
            let parent = Window::new("parent", (400, 300))?;
            parent.show();
            let sheet = Window::sheet(&parent, "sheet", (200, 120))?;
            settle(&[&parent, &sheet], parent.handle());
            assert_centred(&parent, &sheet, parent.handle(), sheet.handle());
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_sheet_outlives_its_parent_until_dropped() -> AureaResult<()> {
            let parent = Window::new("parent", (400, 300))?;
            parent.show();
            let sheet = Window::sheet(&parent, "sheet", (200, 120))?;
            let _ = parent.poll_events();
            let s = sheet.handle();

            // the parent destroys its transient sheet; the handle must stay a live window until
            // dropped
            drop(parent);
            assert_ne!(unsafe { gtk_window_get_group(s) }, null_mut());
            drop(sheet);
            Ok(())
        }
    }
}
