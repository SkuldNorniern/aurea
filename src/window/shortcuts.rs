//! Keyboard shortcuts a window handles before its children.

use super::{KeyCode, Modifiers, Window, native};
use crate::ffi::*;
use crate::platform::ui_thread;
use crate::{AureaError, AureaResult};
use log::error;

impl Window {
    /// Sets the keys this window keeps for itself even while a child view, such as an embedded web
    /// view, has keyboard focus. Replaces the earlier set.
    /// [`Keymap::install`](crate::Keymap::install) does this from a keymap.
    ///
    /// # Errors
    ///
    /// [`AureaError::Unsupported`] for [`KeyCode::Unknown`], which the platform cannot watch for;
    /// the key is logged and the earlier set stays. Also what the platform reports.
    pub fn set_shortcuts(&self, shortcuts: &[(KeyCode, Modifiers)]) -> AureaResult<()> {
        ui_thread::check("Window::set_shortcuts");
        let (keycodes, modifiers) = raw_shortcuts(shortcuts).map_err(|key| {
            error!("Window::set_shortcuts: no native code for {key:?}");
            AureaError::unsupported("shortcut_for_unknown_key")
        })?;
        let count =
            i32::try_from(keycodes.len()).map_err(|_| AureaError::ElementOperationFailed)?;
        let result = unsafe {
            ng_platform_window_set_shortcuts(
                self.handle,
                keycodes.as_ptr(),
                modifiers.as_ptr(),
                count,
            )
        };
        native::plain_status(result)
    }
}

/// Native key codes and modifier bits, or the first key that has no code.
fn raw_shortcuts(shortcuts: &[(KeyCode, Modifiers)]) -> Result<(Vec<u32>, Vec<u32>), KeyCode> {
    shortcuts
        .iter()
        .map(|&(key, mods)| key.to_raw().map(|code| (code, mods.bits())).ok_or(key))
        .collect::<Result<Vec<_>, _>>()
        .map(|raw| raw.into_iter().unzip())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_without_a_native_code_refuses_the_whole_set() {
        let none = Modifiers::default();
        let known = (KeyCode::F5, none);
        assert!(raw_shortcuts(&[known]).is_ok());
        assert_eq!(
            raw_shortcuts(&[known, (KeyCode::Unknown(900), none)]),
            Err(KeyCode::Unknown(900))
        );
    }

    #[cfg(all(test, target_os = "linux", feature = "widgets"))]
    mod gtk {
        // Window shortcuts reach the window while a child widget has focus, on GTK, and typing
        // still reaches a focused native entry.

        use crate::elements::{Container, Element, Orientation, Stack, TextField};
        use crate::{AureaResult, KeyCode, Modifiers, Window, WindowEvent};
        use std::ffi::CStr;
        use std::os::raw::{c_char, c_void};
        use std::thread::sleep;
        use std::time::Duration;

        const GDK_KEY_PRESS: i32 = 8;
        const GDK_KEY_F6: u32 = 0xffc3;
        const GDK_KEY_B: u32 = 0x062;
        const GDK_KEY_ISO_LEFT_TAB: u32 = 0xfe20;
        const GDK_SHIFT_MASK: u32 = 1;

        #[repr(C)]
        struct GdkEventKey {
            kind: i32,
            window: *mut c_void,
            send_event: i8,
            time: u32,
            state: u32,
            keyval: u32,
            length: i32,
            string: *mut c_char,
            hardware_keycode: u16,
            group: u8,
            is_modifier: u32,
        }

        unsafe extern "C" {
            fn gtk_widget_get_window(widget: *mut c_void) -> *mut c_void;
            fn gtk_window_set_focus(window: *mut c_void, focus: *mut c_void);
            fn gtk_entry_get_text(entry: *mut c_void) -> *const c_char;
            fn gdk_event_new(kind: i32) -> *mut GdkEventKey;
            fn gdk_event_free(event: *mut GdkEventKey);
            fn gtk_main_do_event(event: *mut GdkEventKey);
            fn g_object_ref(object: *mut c_void) -> *mut c_void;
            fn gdk_keyval_to_unicode(keyval: u32) -> u32;
        }

        fn window_with_field() -> AureaResult<(Window, *mut c_void)> {
            let mut window = Window::new("shortcuts", (300, 200))?;
            let field = TextField::new()?;
            let entry = field.handle();
            let mut stack = Stack::new(Orientation::Vertical)?;
            stack.add(field)?;
            window.set_content(stack)?;
            window.show();
            for _ in 0..100 {
                let _ = window.poll_events();
                if !unsafe { gtk_widget_get_window(window.handle()) }.is_null() {
                    break;
                }
                sleep(Duration::from_millis(5));
            }
            unsafe { gtk_window_set_focus(window.handle(), entry) };
            Ok((window, entry))
        }

        fn press(window: &Window, keyval: u32) {
            press_with(window, keyval, 0);
        }

        fn press_with(window: &Window, keyval: u32, state: u32) {
            unsafe {
                let event = gdk_event_new(GDK_KEY_PRESS);
                let gdk_window = gtk_widget_get_window(window.handle());
                (*event).window = g_object_ref(gdk_window);
                (*event).send_event = 1;
                (*event).keyval = keyval;
                (*event).state = state;
                let text =
                    char::from_u32(gdk_keyval_to_unicode(keyval)).filter(|c| !c.is_control());
                (*event).length = i32::from(text.is_some());
                gtk_main_do_event(event);
                gdk_event_free(event);
            }
        }

        fn pressed(window: &Window) -> Vec<KeyCode> {
            pressed_with(window)
                .into_iter()
                .map(|(key, _)| key)
                .collect()
        }

        fn pressed_with(window: &Window) -> Vec<(KeyCode, Modifiers)> {
            // A poll stops at its time budget, so one may not reach the input yet.
            (0..10)
                .flat_map(|_| {
                    let events = window.poll_events();
                    sleep(Duration::from_millis(2));
                    events
                })
                .filter_map(|event| match event {
                    WindowEvent::KeyInput {
                        key,
                        pressed: true,
                        modifiers,
                    } => Some((key, modifiers)),
                    _ => None,
                })
                .collect()
        }

        fn entry_text(entry: *mut c_void) -> String {
            unsafe { CStr::from_ptr(gtk_entry_get_text(entry)) }
                .to_string_lossy()
                .into_owned()
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_shortcut_reaches_the_window_and_not_the_child() -> AureaResult<()> {
            let (window, entry) = window_with_field()?;
            window.set_shortcuts(&[(KeyCode::B, Modifiers::default())])?;

            press(&window, GDK_KEY_B);
            assert!(pressed(&window).contains(&KeyCode::B));
            assert_eq!(entry_text(entry), "", "the entry must not see the shortcut");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn typing_still_reaches_a_focused_entry() -> AureaResult<()> {
            let (window, entry) = window_with_field()?;
            window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

            press(&window, GDK_KEY_B);
            let _ = pressed(&window);
            assert_eq!(entry_text(entry), "b");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn shift_tab_arrives_as_tab_with_shift() -> AureaResult<()> {
            // GTK names Shift+Tab ISO_Left_Tab, not Tab
            let (window, _entry) = window_with_field()?;
            press_with(&window, GDK_KEY_ISO_LEFT_TAB, GDK_SHIFT_MASK);
            assert!(
                pressed_with(&window)
                    .iter()
                    .any(|&(key, modifiers)| key == KeyCode::Tab && modifiers.shift)
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn keys_that_are_not_shortcuts_are_still_reported() -> AureaResult<()> {
            let (window, _entry) = window_with_field()?;
            window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

            press(&window, GDK_KEY_F6);
            assert!(pressed(&window).contains(&KeyCode::F6));
            Ok(())
        }
    }

    #[cfg(all(test, windows, feature = "widgets"))]
    mod win32 {
        // Window shortcuts reach the window while a child control has focus.

        use crate::elements::{Container, Element, Orientation, Stack, TextField};
        use crate::{AureaResult, KeyCode, Modifiers, Window, WindowEvent};
        use std::os::raw::c_void;
        use std::thread::sleep;
        use std::time::Duration;

        const WM_KEYDOWN: u32 = 0x0100;
        const VK_F5: usize = 0x74;
        const VK_F6: usize = 0x75;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
        }

        fn window_with_field() -> AureaResult<(Window, *mut c_void)> {
            let mut window = Window::new("shortcuts", (300, 200))?;
            let field = TextField::new()?;
            let child = field.handle();
            let mut stack = Stack::new(Orientation::Vertical)?;
            stack.add(field)?;
            window.set_content(stack)?;
            window.show();
            let _ = window.poll_events();
            Ok((window, child))
        }

        fn key_down_to(child: *mut c_void, vk: usize) {
            unsafe { PostMessageW(child, WM_KEYDOWN, vk, 0) };
        }

        fn pressed(window: &Window) -> Vec<KeyCode> {
            // A poll stops at its time budget, so one may not reach the input yet.
            (0..10)
                .flat_map(|_| {
                    let events = window.poll_events();
                    sleep(Duration::from_millis(2));
                    events
                })
                .filter_map(|event| match event {
                    WindowEvent::KeyInput {
                        key, pressed: true, ..
                    } => Some(key),
                    _ => None,
                })
                .collect()
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_shortcut_typed_into_a_child_reaches_the_window() -> AureaResult<()> {
            let (window, child) = window_with_field()?;
            window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

            key_down_to(child, VK_F5);
            assert_eq!(pressed(&window), [KeyCode::F5]);
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn other_keys_stay_with_the_child() -> AureaResult<()> {
            let (window, child) = window_with_field()?;
            window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;

            key_down_to(child, VK_F6);
            assert!(!pressed(&window).contains(&KeyCode::F6));
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn clearing_shortcuts_gives_keys_back() -> AureaResult<()> {
            let (window, child) = window_with_field()?;
            window.set_shortcuts(&[(KeyCode::F5, Modifiers::default())])?;
            window.set_shortcuts(&[])?;

            key_down_to(child, VK_F5);
            assert!(!pressed(&window).contains(&KeyCode::F5));
            Ok(())
        }
    }
}
