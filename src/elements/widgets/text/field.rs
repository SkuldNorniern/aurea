//! Single-line text input field.

use super::base::TextBase;
use super::{TextFeatures, text_widget};
use crate::AureaResult;
use crate::elements::Element;
use crate::ffi::{
    c_text, ng_platform_create_search_field, ng_platform_create_text_field,
    ng_platform_text_set_placeholder, status,
};
use crate::window::require_ui;
use aurea_foundation::opaque_debug;

/// One line of editable text: a native EDIT, GtkEntry, NSTextField or UITextField.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::TextField;
///
/// let name = TextField::new()?
///     .placeholder("Your name")?
///     .on_change(|change| println!("typed {:?}", change.inserted))?;
/// let secret = TextField::new()?.password(true)?;
/// let search = TextField::search()?;
/// # let _ = (name, secret, search);
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct TextField {
    base: TextBase,
}

text_widget!(TextField);

impl TextField {
    /// An empty field with [`TextFeatures::FIELD`]. Errors off the UI thread or where the platform
    /// has none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_text_field() };
        Ok(Self {
            base: TextBase::new(handle, false, TextFeatures::FIELD)?,
        })
    }

    /// A field for searching: the platform's search box on macOS, Linux and iOS, with its own icon
    /// and clear button; a plain field on Windows. A control of its own, so it cannot be a builder
    /// on [`Self::new`]. Errors as `new` does.
    pub fn search() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_search_field() };
        Ok(Self {
            base: TextBase::new(handle, false, TextFeatures::FIELD)?,
        })
    }

    /// Builder form of [`Self::set_placeholder`].
    pub fn placeholder(self, text: &str) -> AureaResult<Self> {
        self.set_placeholder(text)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_password`].
    pub fn password(self, on: bool) -> AureaResult<Self> {
        self.set_password(on)?;
        Ok(self)
    }

    /// Sets what shows while the field is empty.
    pub fn set_placeholder(&self, text: &str) -> AureaResult<()> {
        let text = c_text(text)?;
        status("TextField::set_placeholder", unsafe {
            ng_platform_text_set_placeholder(self.handle(), text.as_ptr())
        })
    }

    /// Shows dots in place of the text, for passwords. The text still reads back as typed; the
    /// platform blocks copying it out.
    pub fn set_password(&self, on: bool) -> AureaResult<()> {
        self.base.set_secret(on)
    }

    /// A field with these features.
    #[deprecated(since = "0.2.0", note = "use `TextField::new()?.initial_features(f)`")]
    pub fn with_features(features: TextFeatures) -> AureaResult<Self> {
        Self::new()?.initial_features(features)
    }

    /// A field holding `content`.
    #[deprecated(since = "0.2.0", note = "use `TextField::new()?.initial_content(s)`")]
    pub fn with_content(content: &str) -> AureaResult<Self> {
        Self::new()?.initial_content(content)
    }
}

opaque_debug! {
    [] TextField, "TextField" { base }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    use crate::ffi::{NG_TEXT_FEATURE_SECRET, ng_platform_text_set_feature};
    use crate::{AureaResult, Window};
    use std::ffi::c_void;

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn a_password_field_hides_its_text_but_keeps_it() -> AureaResult<()> {
        use crate::elements::{Element, TextField, TextView};

        let _window = Window::new("password", (200, 100))?;
        let field = TextField::new()?.initial_content("hunter2")?;
        field.set_password(true)?;
        assert!(hidden(field.handle()));
        assert_eq!(field.content()?, "hunter2");
        field.set_password(false)?;
        assert!(!hidden(field.handle()));
        let view = TextView::new()?;
        let refused =
            unsafe { ng_platform_text_set_feature(view.handle(), NG_TEXT_FEATURE_SECRET, 1) };
        assert_ne!(refused, 0, "only single-line fields take a password mode");
        Ok(())
    }

    #[cfg(windows)]
    fn hidden(handle: *mut c_void) -> bool {
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }
        const EM_GETPASSWORDCHAR: u32 = 0x00D2;
        unsafe { SendMessageW(handle, EM_GETPASSWORDCHAR, 0, 0) != 0 }
    }

    #[cfg(target_os = "linux")]
    fn hidden(handle: *mut c_void) -> bool {
        unsafe extern "C" {
            fn gtk_entry_get_visibility(entry: *mut c_void) -> i32;
        }
        unsafe { gtk_entry_get_visibility(handle) == 0 }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn hidden(_handle: *mut c_void) -> bool {
        true
    }

    #[cfg(all(test, not(target_os = "android")))]
    mod desktop {
        #[cfg(all(test, feature = "widgets", target_os = "windows"))]
        mod win32 {
            use crate::elements::widgets::tests::win32::{Rect, rect};
            use crate::elements::*;
            use crate::{AureaResult, Window};
            use std::os::raw::c_void;
            use std::ptr::null_mut;

            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
                fn GetDC(hwnd: *mut c_void) -> *mut c_void;
                fn ReleaseDC(hwnd: *mut c_void, dc: *mut c_void) -> i32;
                fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
            }

            #[link(name = "gdi32")]
            unsafe extern "system" {
                fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void;
            }

            const WM_GETFONT: u32 = 0x0031;
            const WM_SETFONT: u32 = 0x0030;
            const WM_DPICHANGED: u32 = 0x02E0;

            #[test]
            #[ignore = "creates native windows; run with --ignored"]
            fn text_field_rejects_bad_initial_text() -> AureaResult<()> {
                let _window = Window::new("field", (400, 300))?;
                assert!(TextField::new()?.initial_content("left\0right").is_err());
                assert_eq!(TextField::new()?.initial_content("")?.content()?, "");
                Ok(())
            }

            fn font_fits(field: *mut c_void) -> (i32, i32) {
                #[link(name = "gdi32")]
                unsafe extern "system" {
                    fn GetTextMetricsW(dc: *mut c_void, metrics: *mut i32) -> i32;
                }
                let mut client = Rect::default();
                let mut metrics = [0i32; 15];
                unsafe {
                    GetClientRect(field, &raw mut client);
                    let dc = GetDC(field);
                    let font = SendMessageW(field, WM_GETFONT, 0, 0) as *mut c_void;
                    let old = SelectObject(dc, font);
                    GetTextMetricsW(dc, metrics.as_mut_ptr());
                    SelectObject(dc, old);
                    ReleaseDC(field, dc);
                }
                (client.bottom - client.top, metrics[0])
            }

            #[test]
            #[ignore = "creates native windows; run with --ignored"]
            fn a_lone_text_field_fits_its_font() -> AureaResult<()> {
                #[link(name = "gdi32")]
                unsafe extern "system" {
                    fn CreateFontW(
                        height: i32,
                        width: i32,
                        escapement: i32,
                        orientation: i32,
                        weight: i32,
                        italic: u32,
                        underline: u32,
                        strike: u32,
                        charset: u32,
                        precision: u32,
                        clip: u32,
                        quality: u32,
                        pitch: u32,
                        face: *const u16,
                    ) -> *mut c_void;
                }
                let mut window = Window::new("field height", (400, 300))?;
                let mut stack = Stack::new(Axis::Column)?;
                let field = TextField::new()?.initial_content("Agjpqy 한글 日本語")?;
                let f = field.handle();
                stack.add(field)?;
                window.set_content(stack)?;
                let (client, font) = font_fits(f);
                assert!(client >= font, "{client} < {font}");

                let big =
                    unsafe { CreateFontW(-40, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, null_mut()) };
                unsafe { SendMessageW(f, WM_SETFONT, big as usize, 0) };
                let root = window.handle();
                let mut at = rect(root);
                unsafe { SendMessageW(root, WM_DPICHANGED, 0x0060_0060, (&raw mut at) as isize) };
                let (client, font) = font_fits(f);
                assert!(client >= font, "{client} < {font} after refont");
                Ok(())
            }

            #[test]
            #[ignore = "creates native windows; run with --ignored"]
            fn a_weighted_field_keeps_its_height_in_a_row() -> AureaResult<()> {
                let mut window = Window::new("field row", (400, 300))?;
                let mut row = Stack::new(Axis::Row)?;
                let field = TextField::new()?.initial_content("Agjpqy")?;
                let button = Button::new("Go")?;
                let (f, b) = (field.handle(), button.handle());
                row.add_weighted(field, 1.0)?;
                row.add(button)?;
                window.set_content(row)?;
                let (field, button) = (rect(f), rect(b));
                let (client, font) = font_fits(f);
                assert!(client >= font, "{client} < {font}");
                assert!(field.bottom - field.top < button.bottom - button.top);
                assert!(field.top >= button.top && field.bottom <= button.bottom);
                Ok(())
            }
        }
    }
}
