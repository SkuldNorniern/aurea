use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_text;
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::os::raw::c_void;

/// Font style for a label. Sizes come from the platform's UI font.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextStyle {
    /// The platform's normal UI text.
    #[default]
    Body,
    /// Body size, semibold.
    Strong,
    /// Smaller than body.
    Small,
    /// Larger and semibold, for a page or section title.
    Heading,
}

/// A text label element.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::Label;
/// use aurea::elements::TextStyle;
///
/// let mut title = Label::with_style("Settings", TextStyle::Heading)?;
/// title.set_text("Preferences")?;
/// # Ok(())
/// # }
/// ```
pub struct Label {
    handle: NativeElement,
}

impl Label {
    /// Create a label with the given text.
    pub fn new(text: &str) -> AureaResult<Self> {
        let text = c_text(text)?;
        let handle = unsafe { ng_platform_create_label(text.as_ptr()) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle),
        })
    }

    /// A label holding `text` in `style`.
    pub fn with_style(text: &str, style: TextStyle) -> AureaResult<Self> {
        let mut label = Self::new(text)?;
        label.set_style(style)?;
        Ok(label)
    }

    /// Sets how the text is drawn; the layout makes room for it.
    pub fn set_style(&mut self, style: TextStyle) -> AureaResult<()> {
        let style = match style {
            TextStyle::Body => NG_TEXT_STYLE_BODY,
            TextStyle::Strong => NG_TEXT_STYLE_STRONG,
            TextStyle::Small => NG_TEXT_STYLE_SMALL,
            TextStyle::Heading => NG_TEXT_STYLE_HEADING,
        };
        let result = unsafe { ng_platform_label_set_style(self.handle.handle(), style) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Replaces the text; the layout makes room for it.
    pub fn set_text(&mut self, text: &str) -> AureaResult<()> {
        let text = c_text(text)?;
        let result = unsafe { ng_platform_label_set_text(self.handle.handle(), text.as_ptr()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }
}

impl Element for Label {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {
        unsafe {
            ng_platform_label_invalidate(self.handle.handle());
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod tests {
    use super::*;

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::TEXT;
        use crate::elements::widgets::tests::gtk::settle;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::ffi::CStr;
        use std::os::raw::{c_char, c_int, c_void};

        unsafe extern "C" {
            fn gtk_widget_get_allocated_height(widget: *mut c_void) -> c_int;
            fn gtk_label_get_text(label: *mut c_void) -> *const c_char;
            fn gtk_label_get_attributes(label: *mut c_void) -> *mut c_void;
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn wrapped_labels_keep_the_window_height() -> AureaResult<()> {
            const LONG: &str = "Permission is hereby granted, free of charge, to any person obtaining a copy \
                                of this software and its documentation files.";
            let mut window = Window::new("labels", 600, 300)?;
            let mut root = Stack::new(Orientation::Vertical)?;
            let mut later = Label::new("short")?;
            later.set_text(LONG)?;
            root.add(later)?;
            for _ in 0..2 {
                root.add(Label::new(LONG)?)?;
            }
            let r = root.handle();
            window.set_content(root)?;
            settle(&window);
            assert_eq!(unsafe { gtk_widget_get_allocated_height(r) }, 300);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn labels_wrap_from_the_leading_edge() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_label_get_line_wrap(label: *mut c_void) -> c_int;
                fn gtk_label_get_xalign(label: *mut c_void) -> f32;
            }
            let _window = Window::new("wrap", 300, 200)?;
            let label = Label::new("long help text")?;
            assert_eq!(unsafe { gtk_label_get_line_wrap(label.handle()) }, 1);
            assert!(unsafe { gtk_label_get_xalign(label.handle()) }.abs() < f32::EPSILON);
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn a_heading_label_carries_its_style() -> AureaResult<()> {
            let _window = Window::new("styles", 400, 300)?;
            let body = Label::new("body")?;
            let heading = Label::with_style("heading", TextStyle::Heading)?;
            assert!(unsafe { gtk_label_get_attributes(body.handle()) }.is_null());
            assert!(!unsafe { gtk_label_get_attributes(heading.handle()) }.is_null());
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn a_shared_label_outlives_its_window() -> AureaResult<()> {
            let mut window = Window::new("label", 400, 300)?;
            let label = Shared::new(Label::new("Ready")?);
            let mut root = Stack::new(Orientation::Vertical)?;
            root.add(label.clone())?;
            window.set_content(root)?;
            label.borrow_mut().set_text(TEXT)?;
            let shown = unsafe { CStr::from_ptr(gtk_label_get_text(label.handle())) };
            assert_eq!(shown.to_str().ok(), Some(TEXT));
            drop(window);
            let _ = label.borrow_mut().set_text("gone");
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::TEXT;
        use crate::elements::widgets::tests::win32::native_text;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsWindow(hwnd: *mut c_void) -> i32;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        #[link(name = "gdi32")]
        unsafe extern "system" {
            fn GetObjectW(object: *mut c_void, size: i32, out: *mut c_void) -> i32;
        }

        const WM_GETFONT: u32 = 0x0031;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_shared_label_changes_after_adding() -> AureaResult<()> {
            let mut window = Window::new("label", 400, 300)?;
            let label = Shared::new(Label::new("Ready")?);
            let mut root = Stack::new(Orientation::Vertical)?;
            root.add(label.clone())?;
            window.set_content(root)?;
            label.borrow_mut().set_text(TEXT)?;
            assert_eq!(native_text(label.handle()), TEXT);
            drop(window);
            assert_eq!(
                unsafe { IsWindow(label.handle()) },
                0,
                "label outlived its window"
            );
            assert!(label.borrow_mut().set_text("gone").is_err());
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_heading_label_is_larger_and_bold() -> AureaResult<()> {
            let _window = Window::new("styles", 400, 300)?;
            let font = |label: &Label| {
                let mut logfont = [0i32; 23];
                unsafe {
                    let font = SendMessageW(label.handle(), WM_GETFONT, 0, 0) as *mut c_void;
                    GetObjectW(font, 92, logfont.as_mut_ptr().cast());
                }
                (logfont[0].abs(), logfont[4])
            };
            let body = Label::with_style("body", TextStyle::Body)?;
            let heading = Label::with_style("heading", TextStyle::Heading)?;
            let ((body_height, _), (heading_height, weight)) = (font(&body), font(&heading));
            assert!(
                heading_height > body_height,
                "{heading_height} vs {body_height}"
            );
            assert!(weight >= 600, "weight {weight}");
            Ok(())
        }
    }
}
