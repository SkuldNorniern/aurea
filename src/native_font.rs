//! The app's font for the parts of a window the system draws: native menus and native widgets.

use std::ffi::CString;
use std::ptr::null;

use crate::AureaResult;
use crate::ffi::{c_text, ng_platform_set_native_font, status};
use crate::platform::ui_thread;
use crate::render::{Font, FontStyle};

/// Sets the font of native menus and native widgets, or with `None` goes back to the system's.
/// Call it on the UI thread. Before the first window it only stores the font.
///
/// The family, size (logical pixels), weight and style of `font` are used; features, variations
/// and vertical text are not. An empty family keeps the system's family, and a size of zero or
/// less keeps the system's size. A family the system does not have is replaced by the system's
/// own substitute, as it is for any text there.
///
/// Where it applies:
/// - Windows: widgets (`Label`, `Button`, `TextField` and the rest of the `widgets` feature), the
///   ones made before the call too. Menus keep the system font: Windows draws the menu bar and
///   popup menus itself, and Aurea does not owner-draw them.
/// - macOS: the same widgets, and the drop-down of every menu and popup menu, the ones made before
///   the call too. The titles in the menu bar are always the system font.
/// - Linux: menus, widgets and the dialogs GTK draws, the ones made before the call too. A file
///   dialog the desktop portal opens is drawn by the portal and keeps its own font.
/// - iOS and Android: [`AureaError::Unsupported`](crate::AureaError::Unsupported), nothing changes.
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
    use crate::render::{Font, FontStyle, FontWeight};

    #[test]
    fn no_size_means_the_system_size() {
        for size in [0.0, -3.0, f32::NAN, f32::INFINITY] {
            assert_eq!(Spec::of(&Font::new("Inter", size)).unwrap().size, 0.0);
        }
        assert_eq!(Spec::of(&Font::new("Inter", 14.0)).unwrap().size, 14.0);
    }

    #[test]
    fn weight_and_style_pass_as_css() {
        let mut font = Font::new("", 12.0).weight(FontWeight::Bold);
        font.style = FontStyle::Italic;
        let spec = Spec::of(&font).unwrap();
        assert_eq!((spec.weight, spec.italic), (700, 1));
        assert!(spec.family.as_bytes().is_empty());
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
