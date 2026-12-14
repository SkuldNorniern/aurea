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
/// A widget's text style (strong, small, heading) keeps its weight and size relative to `font`.
/// The canvas is not touched; its fonts come from the `Theme`.
///
/// # Errors
///
/// [`AureaError::Unsupported`](crate::AureaError::Unsupported) where the platform has no such call, and [`AureaError::InvalidText`](crate::AureaError::InvalidText)
/// when the family holds a NUL byte.
pub fn set_native_font(font: Option<&Font>) -> AureaResult<()> {
    ui_thread::check("set_native_font");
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
        let mut font = Font::new("", 12.0).with_weight(FontWeight::Bold);
        font.style = FontStyle::Italic;
        let spec = Spec::of(&font).unwrap();
        assert_eq!((spec.weight, spec.italic), (700, 1));
        assert!(spec.family.as_bytes().is_empty());
    }

    #[test]
    fn a_nul_in_the_family_is_refused() {
        assert!(Spec::of(&Font::new("A\0B", 12.0)).is_err());
    }
}
