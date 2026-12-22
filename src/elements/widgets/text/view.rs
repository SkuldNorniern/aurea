//! Multi-line text that wraps.

use super::base::TextBase;
use super::{TextControl, TextFeatures, text_widget};
use crate::AureaResult;
use crate::ffi::ng_platform_create_text_view;
use crate::window::require_ui;
use std::os::raw::c_int;

/// Several lines of text, wrapped at the edge: for prose, notes and logs.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::TextView;
///
/// let notes = TextView::with_content(true, "First line\nSecond line")?;
/// let log = TextView::new(false)?;
/// # let _ = (notes, log);
/// # Ok(())
/// # }
/// ```
pub struct TextView {
    base: TextBase,
}

text_widget!(TextView);

impl TextView {
    /// Creates a text view that is editable if `editable` is true.
    pub fn new(editable: bool) -> AureaResult<Self> {
        Self::with_features(TextFeatures::VIEW.read_only(!editable))
    }

    /// Creates a text view with the given features.
    pub fn with_features(features: TextFeatures) -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_text_view(c_int::from(!features.read_only)) };
        Ok(Self {
            base: TextBase::new(handle, true, features)?,
        })
    }

    /// `callback` gets the whole text after each edit the user makes.
    pub fn with_callback<F>(editable: bool, callback: F) -> AureaResult<Self>
    where
        F: Fn(String) + 'static,
    {
        let view = Self::new(editable)?;
        view.base
            .on_change(move |_, text| callback(text.to_owned()))?;
        Ok(view)
    }

    /// Create a text view with initial content.
    pub fn with_content(editable: bool, content: &str) -> AureaResult<Self> {
        let view = Self::new(editable)?;
        view.set_text(content)?;
        Ok(view)
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod tests {
    use super::*;

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::recorder;
        use crate::{AureaResult, Window};

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn a_text_view_ignores_its_own_set() -> AureaResult<()> {
            let _window = Window::new("text", (400, 300))?;
            let (got, on_text) = recorder();
            let mut view = TextView::with_callback(true, on_text)?;
            view.set_content("from code")?;
            assert!(got.borrow().is_empty());
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::TEXT;
        use crate::elements::widgets::tests::win32::wide;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::cell::RefCell;
        use std::os::raw::c_void;
        use std::rc::Rc;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const EM_REPLACESEL: u32 = 0x00C2;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_text_view_reports_changes() -> AureaResult<()> {
            let got = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&got);
            let mut window = Window::new("changes", (400, 300))?;
            let view = Shared::new(TextView::with_callback(true, move |s| {
                seen.borrow_mut().push(s);
            })?);
            let mut root = Stack::new(Orientation::Vertical)?;
            root.add_weighted(view.clone(), 1.0)?;
            window.set_content(root)?;
            let typed = wide(TEXT);
            unsafe { SendMessageW(view.handle(), EM_REPLACESEL, 1, typed.as_ptr() as isize) };
            assert_eq!(got.borrow().last().map(String::as_str), Some(TEXT));
            Ok(())
        }

        #[repr(C)]
        struct CharFormat {
            size: u32,
            mask: u32,
            effects: u32,
            height: i32,
            offset: i32,
            color: u32,
            charset: u8,
            pitch: u8,
            face: [u16; 32],
            rest: [u8; 26],
        }

        impl CharFormat {
            fn new() -> Self {
                Self {
                    size: u32::try_from(size_of::<Self>()).unwrap_or(0),
                    mask: 0,
                    effects: 0,
                    height: 0,
                    offset: 0,
                    color: 0,
                    charset: 0,
                    pitch: 0,
                    face: [0; 32],
                    rest: [0; 26],
                }
            }
        }

        const EM_GETCHARFORMAT: u32 = 0x043A;
        const EM_SETCHARFORMAT: u32 = 0x0444;
        const SCF_DEFAULT: usize = 0;
        const SCF_ALL: usize = 4;

        fn char_format(hwnd: *mut c_void) -> (u32, i32, String) {
            let mut f = CharFormat::new();
            unsafe { SendMessageW(hwnd, EM_GETCHARFORMAT, SCF_DEFAULT, (&raw mut f) as isize) };
            let face = String::from_utf16_lossy(
                &f.face[..f.face.iter().position(|&c| c == 0).unwrap_or(32)],
            );
            (f.color, f.height, face)
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_styled_text_view_keeps_its_look_when_attached() -> AureaResult<()> {
            const CFM_COLOR_SIZE_FACE: u32 = 0x4000_0000 | 0x8000_0000 | 0x2000_0000;
            let mut window = Window::new("text look", (400, 300))?;
            let view = TextView::with_content(false, "light on dark")?;
            let v = view.handle();
            let mut f = CharFormat::new();
            f.mask = CFM_COLOR_SIZE_FACE;
            f.height = 220;
            f.color = 0x00EC_E2D7;
            for (to, from) in f.face.iter_mut().zip("Consolas".encode_utf16()) {
                *to = from;
            }
            unsafe {
                SendMessageW(v, EM_SETCHARFORMAT, SCF_DEFAULT, (&raw mut f) as isize);
                SendMessageW(v, EM_SETCHARFORMAT, SCF_ALL, (&raw mut f) as isize);
            }
            let styled = char_format(v);
            assert_eq!(styled, (0x00EC_E2D7, 220, "Consolas".to_owned()));
            let mut root = Stack::new(Orientation::Vertical)?;
            root.add_weighted(view, 1.0)?;
            window.set_content(root)?;
            assert_eq!(char_format(v), styled);

            unsafe extern "C" {
                fn ng_windows_set_font(
                    hwnd: *mut c_void,
                    font: *mut c_void,
                    redraw: i32,
                    keep: i32,
                );
            }
            #[link(name = "gdi32")]
            unsafe extern "system" {
                fn GetStockObject(object: i32) -> *mut c_void;
            }
            const DEFAULT_GUI_FONT: i32 = 17;
            unsafe { ng_windows_set_font(v, GetStockObject(DEFAULT_GUI_FONT), 1, 1) };
            assert_eq!(char_format(v), styled, "a new font for a new scale");
            Ok(())
        }
    }
}
