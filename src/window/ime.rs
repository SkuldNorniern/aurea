//! Input method: where its candidate window sits and whether it is on. And what the keyboard
//! types.

use std::ops::Range;

use super::{KeyboardState, Window};
use crate::AureaResult;
use crate::input::{ime, keyboard};
use crate::platform::ui_thread;
use crate::render::Rect;

impl Window {
    /// Tells the input method where the text caret is, in logical pixels relative to the content,
    /// so its candidate window opens beside the text instead of in a corner.
    pub fn set_ime_cursor_area(&self, area: Rect) -> AureaResult<()> {
        ui_thread::check("Window::set_ime_cursor_area");
        ime::set_cursor_area(self.handle, area)
    }

    /// Lets an input method compose in this window, or keeps it out so keys type as they are:
    /// off where no text field has focus, so a shortcut key is not taken into a composition, and
    /// for a password. On by default; systems without the switch keep it on.
    pub fn set_ime_allowed(&self, allowed: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_ime_allowed");
        ime::set_allowed(self.handle, allowed)
    }

    /// Whether Caps Lock is on and whether the keys type Latin letters, now. A change comes as
    /// [`WindowEvent::KeyboardChanged`](crate::WindowEvent::KeyboardChanged). All off on iOS and
    /// Android.
    pub fn keyboard_state(&self) -> KeyboardState {
        ui_thread::check("Window::keyboard_state");
        keyboard::state()
    }

    /// Gives the input method `text`, the text around the caret without what is being composed, and
    /// the `selection` in it in bytes, empty at the caret. It can then convert text that is already
    /// typed, and asks for the change with [`WindowEvent::ImeSelect`](crate::WindowEvent::ImeSelect).
    /// A paragraph is enough. Never pass a password. Windows and Linux use it; elsewhere it does
    /// nothing.
    pub fn set_ime_text(&self, text: &str, selection: Range<usize>) -> AureaResult<()> {
        ui_thread::check("Window::set_ime_text");
        ime::set_text(self.handle, Some((text, selection)))
    }

    /// Takes back the text of [`set_ime_text`](Self::set_ime_text), as when no field has focus.
    pub fn clear_ime_text(&self) -> AureaResult<()> {
        ui_thread::check("Window::clear_ime_text");
        ime::set_text(self.handle, None)
    }
}

#[cfg(test)]
mod tests {

    #[cfg(all(test, windows))]
    mod win32 {
        mod keyboard {
            use crate::{AureaResult, Window, WindowEvent};
            use std::os::raw::c_void;

            const WM_KEYDOWN: u32 = 0x0100;
            const VK_CAPITAL: usize = 0x14;

            #[link(name = "user32")]
            unsafe extern "system" {
                fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
                fn GetKeyboardState(keys: *mut u8) -> i32;
                fn SetKeyboardState(keys: *const u8) -> i32;
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn turning_caps_lock_on_or_off_tells_the_window() -> AureaResult<()> {
                let window = Window::new("keyboard", (300, 200))?;
                window.show();
                let _ = window.poll_events();
                let mut keys = [0_u8; 256];
                unsafe { GetKeyboardState(keys.as_mut_ptr()) };
                for _ in 0..2 {
                    let on = !window.keyboard_state().caps_lock;
                    // the lock is the low bit, kept for this thread alone
                    keys[VK_CAPITAL] ^= 1;
                    unsafe { SetKeyboardState(keys.as_ptr()) };
                    unsafe { SendMessageW(window.handle(), WM_KEYDOWN, VK_CAPITAL, 0) };
                    let told = window
                        .poll_events()
                        .into_iter()
                        .find_map(|event| match event {
                            WindowEvent::KeyboardChanged(state) => Some(state.caps_lock),
                            _ => None,
                        });
                    assert_eq!(told, Some(on));
                    assert_eq!(window.keyboard_state().caps_lock, on);
                }
                Ok(())
            }
        }

        #[cfg(all(test, windows, feature = "ime"))]
        mod ime {
            // Input method messages reach the application as preedit and text events.

            use crate::{AureaResult, Window, WindowEvent};
            use std::os::raw::c_void;

            const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
            const WM_IME_COMPOSITION: u32 = 0x010F;
            const WM_CHAR: u32 = 0x0102;
            const GCS_RESULTSTR: isize = 0x0800;
            const WM_IME_REQUEST: u32 = 0x0288;
            const IMR_RECONVERTSTRING: usize = 0x0004;
            const IMR_CONFIRMRECONVERTSTRING: usize = 0x0005;

            /// A `RECONVERTSTRING` and the text after it. In `head`, 4 and 5 are the length and the
            /// byte offset of what is selected.
            #[repr(C)]
            struct Reconvert {
                head: [u32; 8],
                text: [u16; 6],
            }

            #[link(name = "user32")]
            unsafe extern "system" {
                fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
            }

            #[link(name = "imm32")]
            unsafe extern "system" {
                fn ImmGetContext(hwnd: *mut c_void) -> *mut c_void;
                fn ImmReleaseContext(hwnd: *mut c_void, imc: *mut c_void) -> i32;
            }

            fn has_context(window: &Window) -> bool {
                let imc = unsafe { ImmGetContext(window.handle()) };
                if imc.is_null() {
                    return false;
                }
                unsafe { ImmReleaseContext(window.handle(), imc) };
                true
            }

            fn send(window: &Window, msg: u32, l: isize) {
                unsafe { SendMessageW(window.handle(), msg, 0, l) };
            }

            fn opened() -> AureaResult<Window> {
                let window = Window::new("ime", (300, 200))?;
                window.show();
                let _ = window.poll_events();
                Ok(window)
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn ending_a_composition_clears_the_preedit() -> AureaResult<()> {
                let window = opened()?;
                send(&window, WM_IME_ENDCOMPOSITION, 0);

                let preedits: Vec<_> = window
                    .poll_events()
                    .into_iter()
                    .filter_map(|event| match event {
                        WindowEvent::ImePreedit { text, cursor } => Some((text, cursor)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(preedits, [(String::new(), None)]);
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn a_preedit_clears_once() -> AureaResult<()> {
                let window = opened()?;
                send(&window, WM_IME_ENDCOMPOSITION, 0);
                send(&window, WM_IME_ENDCOMPOSITION, 0);

                let clears = window
                    .poll_events()
                    .into_iter()
                    .filter(|event| matches!(event, WindowEvent::ImePreedit { .. }))
                    .count();
                assert_eq!(clears, 1);
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn the_input_method_reads_typed_text_and_picks_part_of_it() -> AureaResult<()> {
                let window = opened()?;
                let text = "a😀한글";
                window.set_ime_text(text, text.len()..text.len())?;
                let ask = |request: usize, to: isize| unsafe {
                    SendMessageW(window.handle(), WM_IME_REQUEST, request, to)
                };
                assert_eq!(ask(IMR_RECONVERTSTRING, 0), 44, "the size it needs");
                let mut answer = Reconvert {
                    head: [44, 0, 0, 0, 0, 0, 0, 0],
                    text: [0; 6],
                };
                let held = &raw mut answer;
                let at = held as isize;
                assert_eq!(ask(IMR_RECONVERTSTRING, at), 44);
                assert_eq!(String::from_utf16_lossy(&answer.text[..5]), text);
                assert_eq!(answer.head[4..6], [0, 10], "nothing selected, at the end");

                // the emoji and the syllable after it, in units and bytes
                unsafe { ((*held).head[4], (*held).head[5]) = (3, 2) };
                assert_eq!(ask(IMR_CONFIRMRECONVERTSTRING, at), 1);
                let picked = window
                    .poll_events()
                    .into_iter()
                    .find_map(|event| match event {
                        WindowEvent::ImeSelect { from, to } => Some((from, to)),
                        _ => None,
                    });
                assert_eq!(picked, Some((-3, -1)));
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn an_empty_result_types_nothing() -> AureaResult<()> {
                let window = opened()?;
                send(&window, WM_IME_COMPOSITION, GCS_RESULTSTR);

                let typed = window
                    .poll_events()
                    .into_iter()
                    .any(|event| matches!(event, WindowEvent::TextInput { .. }));
                assert!(!typed);
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn keeping_the_input_method_out_detaches_it_until_let_back() -> AureaResult<()> {
                let window = opened()?;
                assert!(has_context(&window), "on by default");
                window.set_ime_allowed(false)?;
                assert!(!has_context(&window), "kept out");
                window.set_ime_allowed(true)?;
                assert!(has_context(&window), "let back");
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn typed_text_arrives_while_the_input_method_is_out() -> AureaResult<()> {
                let window = opened()?;
                window.set_ime_allowed(false)?;
                for unit in "한a".encode_utf16() {
                    unsafe { SendMessageW(window.handle(), WM_CHAR, usize::from(unit), 0) };
                }

                let mut typed = String::new();
                for _ in 0..10 {
                    for event in window.poll_events() {
                        if let WindowEvent::TextInput { text } = event {
                            typed += &text;
                        }
                    }
                }
                assert_eq!(typed, "한a");
                Ok(())
            }
        }
        #[cfg(all(test, windows, feature = "text-input"))]
        mod text {
            // Text typed in any script has to arrive intact.

            use crate::{AureaResult, Window, WindowEvent};
            use std::os::raw::c_void;
            use std::thread::sleep;
            use std::time::Duration;

            const WM_CHAR: u32 = 0x0102;

            #[link(name = "user32")]
            unsafe extern "system" {
                fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
                fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
            }

            fn type_unit(window: &Window, unit: u16) {
                unsafe { SendMessageW(window.handle(), WM_CHAR, unit as usize, 0) };
            }

            fn typed_text(window: &Window) -> String {
                // A poll stops at its time budget, so one may not reach the input yet.
                (0..10)
                    .flat_map(|_| {
                        let events = window.poll_events();
                        sleep(Duration::from_millis(2));
                        events
                    })
                    .filter_map(|event| match event {
                        WindowEvent::TextInput { text } => Some(text),
                        _ => None,
                    })
                    .collect()
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn text_outside_the_ansi_codepage_arrives_intact() -> AureaResult<()> {
                let window = Window::new("text", (300, 200))?;
                window.show();
                let _ = window.poll_events();

                type_unit(&window, 0xD55C);
                type_unit(&window, 0x0416);

                assert_eq!(typed_text(&window), "한Ж");
                Ok(())
            }

            /// A focused canvas gets keys through the message loop, as dispatched `WM_CHAR`s.
            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn text_typed_into_a_canvas_arrives_intact() -> AureaResult<()> {
                use crate::elements::Element;
                use crate::render::{Canvas, RendererBackend};

                let mut window = Window::new("canvas text", (300, 200))?;
                let canvas = Canvas::new((200, 100), RendererBackend::Cpu)?;
                let handle = canvas.handle();
                window.set_content(canvas)?;
                window.show();
                let _ = window.poll_events();

                // Thai and an emoji sit outside every East Asian ANSI code page.
                for unit in "가ก😀".encode_utf16() {
                    unsafe { PostMessageW(handle, WM_CHAR, usize::from(unit), 0) };
                }

                assert_eq!(typed_text(&window), "가ก😀");
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn a_surrogate_pair_arrives_as_one_character() -> AureaResult<()> {
                let window = Window::new("text", (300, 200))?;
                window.show();
                let _ = window.poll_events();

                for unit in "\u{1F600}".encode_utf16() {
                    type_unit(&window, unit);
                }

                assert_eq!(typed_text(&window), "\u{1F600}");
                Ok(())
            }

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn a_window_title_keeps_its_script() -> AureaResult<()> {
                const WM_GETTEXT: u32 = 0x000D;

                let window = Window::new("한글 제목", (300, 200))?;
                window.set_title("Ω 제목 テスト")?;

                let mut buf = [0u16; 64];
                let len = unsafe {
                    SendMessageW(
                        window.handle(),
                        WM_GETTEXT,
                        buf.len(),
                        buf.as_mut_ptr() as isize,
                    )
                };
                let len = usize::try_from(len).unwrap_or(0);

                assert_eq!(String::from_utf16_lossy(&buf[..len]), "Ω 제목 テスト");
                Ok(())
            }
        }
    }

    #[cfg(all(test, target_os = "linux", feature = "ime"))]
    mod gtk {
        use crate::elements::Label;
        use crate::{AureaResult, Window, WindowEvent};
        use std::os::raw::{c_char, c_int, c_void};
        use std::thread::sleep;
        use std::time::Duration;

        const GDK_KEY_PRESS: i32 = 8;
        const GDK_KEY_A: u32 = 0x061;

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
            fn ng_linux_content_origin(window: *mut c_void, x: *mut c_int, y: *mut c_int);
            fn ng_linux_ime_active(window: *mut c_void) -> c_int;
            fn ng_linux_ime_composing(window: *mut c_void) -> c_int;
            fn gtk_container_check_resize(container: *mut c_void);
            fn gtk_widget_get_window(widget: *mut c_void) -> *mut c_void;
            fn gdk_event_new(kind: i32) -> *mut GdkEventKey;
            fn gdk_event_free(event: *mut GdkEventKey);
            fn gtk_main_do_event(event: *mut GdkEventKey);
            fn g_object_ref(object: *mut c_void) -> *mut c_void;
            fn g_strdup(text: *const c_char) -> *mut c_char;
            fn g_object_get_data(object: *mut c_void, key: *const c_char) -> *mut c_void;
            fn gtk_im_context_delete_surrounding(
                context: *mut c_void,
                offset: c_int,
                count: c_int,
            ) -> c_int;
        }

        #[test]
        #[cfg(feature = "menu")]
        #[ignore = "creates a native window; run with --ignored"]
        fn the_caret_area_counts_from_below_the_menu_bar() -> AureaResult<()> {
            let origin = |menu: bool| -> AureaResult<(c_int, c_int)> {
                let mut window = Window::new("ime menu", (300, 200))?;
                if menu {
                    window
                        .create_menu_bar()?
                        .add_submenu("File")?
                        .add_item("Quit", || {})?;
                }
                window.set_content(Label::new("body")?)?;
                window.show();
                let _ = window.poll_events();
                // Mapping can precede GTK's next layout tick. Compare allocated
                // content origins, not a child's initial (-1, -1) allocation.
                unsafe { gtk_container_check_resize(window.handle()) };
                let (mut x, mut y) = (0, 0);
                unsafe { ng_linux_content_origin(window.handle(), &mut x, &mut y) };
                Ok((x, y))
            };
            let (plain_x, plain_y) = origin(false)?;
            let (menu_x, menu_y) = origin(true)?;
            assert_eq!(menu_x, plain_x);
            assert!(
                menu_y > plain_y,
                "menu bar pushes content down: {plain_y} -> {menu_y}"
            );
            Ok(())
        }

        fn opened() -> AureaResult<Window> {
            let window = Window::new("ime keys", (300, 200))?;
            window.show();
            for _ in 0..100 {
                let _ = window.poll_events();
                if !unsafe { gtk_widget_get_window(window.handle()) }.is_null() {
                    break;
                }
                sleep(Duration::from_millis(5));
            }
            Ok(window)
        }

        fn press_a(window: &Window) {
            unsafe {
                let event = gdk_event_new(GDK_KEY_PRESS);
                (*event).window = g_object_ref(gtk_widget_get_window(window.handle()));
                (*event).send_event = 1;
                (*event).keyval = GDK_KEY_A;
                (*event).length = 1;
                (*event).string = g_strdup(c"a".as_ptr());
                gtk_main_do_event(event);
                gdk_event_free(event);
            }
        }

        fn typed(window: &Window) -> Vec<String> {
            let mut texts = Vec::new();
            for _ in 0..10 {
                for event in window.poll_events() {
                    if let WindowEvent::TextInput { text } = event {
                        texts.push(text);
                    }
                }
                sleep(Duration::from_millis(2));
            }
            texts
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn keys_skip_the_input_method_while_it_is_out() -> AureaResult<()> {
            let window = opened()?;
            let handle = window.handle();
            assert_eq!(unsafe { ng_linux_ime_active(handle) }, 1, "on by default");

            window.set_ime_allowed(false)?;
            assert_eq!(unsafe { ng_linux_ime_active(handle) }, 0, "kept out");
            press_a(&window);
            assert_eq!(typed(&window), ["a"]);
            assert_eq!(
                unsafe { ng_linux_ime_composing(handle) },
                0,
                "nothing composes"
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn deleting_typed_text_counts_from_what_was_deleted_before() -> AureaResult<()> {
            let window = opened()?;
            let text = "a한글";
            window.set_ime_text(text, text.len()..text.len())?;
            // the window's input method: its widget, then its context
            let context = unsafe {
                let ime = g_object_get_data(window.handle(), c"aurea-ime".as_ptr());
                *ime.cast::<*mut c_void>().add(1)
            };
            let delete =
                |count: c_int| unsafe { gtk_im_context_delete_surrounding(context, -count, count) };
            assert_eq!([delete(2), delete(2), delete(1)], [1, 0, 1]);
            let picked: Vec<_> = window
                .poll_events()
                .into_iter()
                .filter_map(|event| match event {
                    WindowEvent::ImeSelect { from, to } => Some((from, to)),
                    _ => None,
                })
                .collect();
            assert_eq!(picked, [(-2, 0), (-1, 0)]);
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn the_input_method_comes_back_after_it_is_let_back() -> AureaResult<()> {
            let window = opened()?;
            let handle = window.handle();
            window.set_ime_allowed(false)?;
            window.set_ime_allowed(true)?;
            assert_eq!(unsafe { ng_linux_ime_active(handle) }, 1, "let back");
            Ok(())
        }
    }
}
