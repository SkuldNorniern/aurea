//! The app's font for the parts of a window the system draws: native menus and native widgets.

use std::ffi::CString;
use std::ptr::null;
use std::sync::{Arc, Mutex, PoisonError};

use crate::AureaResult;
use crate::ffi::{c_text, ng_platform_add_native_font, ng_platform_set_native_font, status};
use crate::platform::ui_thread;
use crate::render::{Font, FontStyle};
use aurea_render::internal::registered_fonts;
use aurea_render::text::FontBytes;

/// Sets the font of native menus and native widgets, or with `None` goes back to the system's.
/// Call it on the UI thread. Before the first window it only stores the font.
///
/// Uses the family, size (logical pixels), weight and style of `font`. An empty family or a size
/// of zero or less keeps the system's. The family is one the system has, or one that
/// [`fonts::register`](crate::render::fonts::register) added before. Another one gets the system's
/// substitute.
///
/// Existing widgets change too:
/// - Windows: widgets and menus, except the one of the title bar.
/// - macOS: widgets and menus, except the titles in the menu bar.
/// - Linux: menus, widgets and GTK dialogs. A file dialog from the desktop portal keeps its font.
/// - iOS and Android: [`AureaError::Unsupported`](crate::AureaError::Unsupported).
///
/// A widget's text style (strong, small, heading) keeps its weight and size relative to `font`. On
/// Linux a fixed-width text widget keeps its fixed-width family. The canvas keeps the fonts of
/// its `Theme`.
///
/// ```rust,no_run
/// use aurea::render::Font;
///
/// # fn main() -> aurea::AureaResult<()> {
/// aurea::elements::set_native_font(Some(&Font::new("Noto Sans", 14.0)))?;
/// // later, back to the system's
/// aurea::elements::set_native_font(None)?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`AureaError::Unsupported`](crate::AureaError::Unsupported) where the platform has no such
/// call, [`AureaError::InvalidText`](crate::AureaError::InvalidText) when the family holds a NUL
/// byte, and [`AureaError::NotMainThread`](crate::AureaError::NotMainThread) off the UI thread.
pub fn set_native_font(font: Option<&Font>) -> AureaResult<()> {
    ui_thread::require()?;
    let spec = font.map(Spec::of).transpose()?;
    if let Some(font) = font {
        hand_over(&font.family);
    }
    let code = unsafe {
        match &spec {
            Some(spec) => ng_platform_set_native_font(
                spec.family.as_ptr(),
                spec.size,
                spec.weight,
                spec.italic,
            ),
            None => ng_platform_set_native_font(null(), 0.0, 0, 0),
        }
    };
    status("set a native font", code)
}

/// Gives the registered fonts called `family` to the system, which only knows its own.
fn hand_over(family: &str) {
    static GIVEN: Mutex<Vec<FontBytes>> = Mutex::new(Vec::new());
    let mut given = GIVEN.lock().unwrap_or_else(PoisonError::into_inner);
    for font in registered_fonts(family) {
        if given.iter().any(|old| Arc::ptr_eq(old, &font)) {
            continue;
        }
        let bytes = (*font).as_ref();
        // SAFETY: the bytes are readable, and `given` keeps them for good.
        let code = unsafe { ng_platform_add_native_font(bytes.as_ptr(), bytes.len()) };
        if let Err(error) = status("add a native font", code) {
            log::debug!("the system does not take the font {family}: {error}");
        }
        given.push(font);
    }
}

/// What the native layer takes: `size` 0 for the system's, `weight` as a CSS number.
struct Spec {
    family: CString,
    size: f32,
    weight: i32,
    italic: i32,
}

impl Spec {
    fn of(font: &Font) -> AureaResult<Self> {
        Ok(Self {
            family: c_text(font.family.as_bytes())?,
            size: if font.size.is_finite() && font.size > 0.0 {
                font.size
            } else {
                0.0
            },
            weight: i32::from(font.weight.number()),
            italic: i32::from(font.style == FontStyle::Italic),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Spec;
    #[cfg(all(target_os = "linux", feature = "widgets"))]
    use crate::AureaResult;
    use crate::render::Font;
    #[cfg(any(windows, target_os = "linux"))]
    use crate::render::fonts;

    /// The family the system gives for `family`: itself, or a substitute.
    #[cfg(windows)]
    fn system_family(family: &str) -> String {
        use std::ffi::c_void;
        use std::ptr::null_mut;

        #[link(name = "gdi32")]
        #[allow(non_snake_case)]
        unsafe extern "system" {
            fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
            fn DeleteDC(dc: *mut c_void) -> i32;
            fn DeleteObject(object: *mut c_void) -> i32;
            fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void;
            fn GetTextFaceW(dc: *mut c_void, count: i32, name: *mut u16) -> i32;
            fn CreateFontIndirectW(font: *const LogFont) -> *mut c_void;
        }

        /// `LOGFONTW`, all 0 but the name.
        #[repr(C)]
        struct LogFont {
            rest: [i32; 7],
            face: [u16; 32],
        }

        let mut font = LogFont {
            rest: [0; 7],
            face: [0; 32],
        };
        for (to, from) in font.face.iter_mut().zip(family.encode_utf16()) {
            *to = from;
        }
        let mut name = [0u16; 32];
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let made = CreateFontIndirectW(&font);
            let old = SelectObject(dc, made);
            GetTextFaceW(dc, 32, name.as_mut_ptr());
            SelectObject(dc, old);
            DeleteObject(made);
            DeleteDC(dc);
        }
        let len = name.iter().position(|unit| *unit == 0).unwrap_or(32);
        String::from_utf16_lossy(&name[..len])
    }

    #[cfg(target_os = "linux")]
    fn system_family(family: &str) -> String {
        use std::ffi::{CStr, CString, c_char, c_int, c_void};
        use std::ptr::{null, null_mut};

        #[link(name = "fontconfig")]
        unsafe extern "C" {
            fn FcNameParse(name: *const c_char) -> *mut c_void;
            fn FcConfigSubstitute(config: *mut c_void, pattern: *mut c_void, kind: c_int) -> c_int;
            fn FcDefaultSubstitute(pattern: *mut c_void);
            fn FcFontMatch(
                config: *mut c_void,
                pattern: *mut c_void,
                result: *mut c_int,
            ) -> *mut c_void;
            fn FcPatternGetString(
                pattern: *mut c_void,
                object: *const c_char,
                nth: c_int,
                out: *mut *const c_char,
            ) -> c_int;
        }

        let family = CString::new(family).expect("no NUL");
        let (mut result, mut name) = (0, null());
        unsafe {
            let pattern = FcNameParse(family.as_ptr());
            FcConfigSubstitute(null_mut(), pattern, 0);
            FcDefaultSubstitute(pattern);
            let font = FcFontMatch(null_mut(), pattern, &mut result);
            FcPatternGetString(font, c"family".as_ptr(), 0, &mut name);
            CStr::from_ptr(name).to_string_lossy().into_owned()
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "needs the fonts of a desktop system; run with --ignored"]
    fn the_system_finds_a_registered_font() {
        let font = include_bytes!("../aurea-render/fonts/Tuffy.ttf");
        fonts::register(font.as_slice()).expect("Tuffy");
        assert_ne!(system_family("Tuffy"), "Tuffy");
        super::set_native_font(Some(&Font::new("Tuffy", 0.0))).expect("set");
        assert_eq!(system_family("Tuffy"), "Tuffy");
    }

    #[test]
    fn a_nul_in_the_family_is_refused() {
        assert!(Spec::of(&Font::new("A\0B", 12.0)).is_err());
    }

    #[cfg(all(target_os = "linux", feature = "widgets"))]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_fixed_width_editor_keeps_its_face() -> AureaResult<()> {
        use crate::elements::set_native_font;
        use crate::elements::{Axis, Button, Element, Stack, TextEditor};
        use crate::{Container, Window};
        use std::ffi::{CStr, c_char, c_void};
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        #[link(name = "gtk-3")]
        #[link(name = "pango-1.0")]
        unsafe extern "C" {
            fn gtk_bin_get_child(bin: *mut c_void) -> *mut c_void;
            fn gtk_widget_get_pango_context(widget: *mut c_void) -> *mut c_void;
            fn pango_context_get_font_description(context: *mut c_void) -> *mut c_void;
            fn pango_font_description_get_family(font: *mut c_void) -> *const c_char;
        }

        fn family(widget: *mut c_void) -> String {
            unsafe {
                let font = pango_context_get_font_description(gtk_widget_get_pango_context(widget));
                CStr::from_ptr(pango_font_description_get_family(font))
                    .to_string_lossy()
                    .into_owned()
            }
        }

        let mut window = Window::new("native font", (400, 300))?;
        let mut stack = Stack::new(Axis::Column)?;
        let button = Button::new("Save")?;
        let editor = TextEditor::new()?.initial_content("iiiiii\nMMMMMM")?;
        // the editor's handle is its scrolled window, with the text box inside
        let (button_at, editor_at) = (button.handle(), editor.handle());
        stack.add(button)?;
        stack.add_weighted(editor, 1.0)?;
        window.set_content(stack)?;
        window.show();
        set_native_font(Some(&Font::new("Aurea Test Serif", 13.0)))?;
        let end = Instant::now() + Duration::from_millis(400);
        while Instant::now() < end {
            window.poll_events();
            sleep(Duration::from_millis(10));
        }
        let button_face = family(button_at.cast());
        let editor_face = family(unsafe { gtk_bin_get_child(editor_at.cast()) });
        set_native_font(None)?;
        assert_eq!(button_face, "Aurea Test Serif");
        assert!(editor_face.to_lowercase().contains("mono"), "{editor_face}");
        Ok(())
    }
}
