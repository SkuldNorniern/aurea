use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;
use std::any::Any;
use std::boxed::Box as StdBox;

/// When a [`ScrollView`] shows its scroll bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ScrollbarPolicy {
    /// Only while the content overflows.
    #[default]
    Auto,
    /// Always; disabled while the content fits, so the width never changes.
    Always,
}

/// Scrolls one element up and down.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Label, ScrollView, ScrollbarPolicy};
///
/// let mut scroll = ScrollView::new()?
///     .child(Label::new("A long page")?)?
///     .scrollbar(ScrollbarPolicy::Always)?;
/// scroll.set_content(Label::new("Replaced")?)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct ScrollView {
    handle: NativeElement,
    content: Option<StdBox<dyn Any>>,
}

impl ScrollView {
    /// An empty scroll view. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_scroll_view() };
        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(Self {
            handle: NativeElement::new(handle),
            content: None,
        })
    }

    /// Builder form of [`Self::set_content`].
    pub fn child<E: Element + 'static>(mut self, element: E) -> AureaResult<Self> {
        self.set_content(element)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_scrollbar`].
    pub fn scrollbar(mut self, policy: ScrollbarPolicy) -> AureaResult<Self> {
        self.set_scrollbar(policy)?;
        Ok(self)
    }

    /// A scroll view showing `content`.
    #[deprecated(since = "0.2.0", note = "use `ScrollView::new()?.child(content)`")]
    pub fn with_content<E: Element + 'static>(content: E) -> AureaResult<Self> {
        Self::new()?.child(content)
    }

    /// Replaces the content; the old content is destroyed.
    pub fn set_content<E: Element + 'static>(&mut self, content: E) -> AureaResult<()> {
        let native = content.native();
        let child = native.live()?;
        let result = unsafe { ng_platform_scroll_view_set_content(self.handle.live()?, child) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        native.released_to_parent();
        self.content = Some(StdBox::new(content));
        Ok(())
    }

    /// Sets when the scroll bar shows.
    pub fn set_scrollbar(&mut self, policy: ScrollbarPolicy) -> AureaResult<()> {
        let code = match policy {
            ScrollbarPolicy::Auto => NG_SCROLLBAR_AUTO,
            ScrollbarPolicy::Always => NG_SCROLLBAR_ALWAYS,
        };
        let result = unsafe { ng_platform_scroll_view_set_scrollbar(self.handle.live()?, code) };
        status("ScrollView::set_scrollbar", result)
    }
}

impl Element for ScrollView {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

opaque_debug! {
    [] ScrollView, "ScrollView" { handle }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::gtk::settle;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_scroll_view_scrolls_tall_content() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_scrolled_window_get_vadjustment(scroll: *mut c_void) -> *mut c_void;
                fn gtk_adjustment_get_upper(adjustment: *mut c_void) -> f64;
                fn gtk_adjustment_get_page_size(adjustment: *mut c_void) -> f64;
            }
            let mut window = Window::new("scroll", (300, 200))?;
            let mut stack = Stack::new(Axis::Column)?;
            for i in 0..40 {
                stack.add(Label::new(&format!("row {i}"))?)?;
            }
            let scroll = Shared::new(ScrollView::new()?.child(stack)?);
            window.set_content(scroll.clone())?;
            settle(&window);
            let adjustment = unsafe { gtk_scrolled_window_get_vadjustment(scroll.handle()) };
            let (upper, page) = unsafe {
                (
                    gtk_adjustment_get_upper(adjustment),
                    gtk_adjustment_get_page_size(adjustment),
                )
            };
            assert!(page > 0.0 && upper > 4.0 * page, "{upper} {page}");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_scroll_view_reveals_the_focused_control() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_scrolled_window_get_vadjustment(scroll: *mut c_void) -> *mut c_void;
                fn gtk_adjustment_get_value(adjustment: *mut c_void) -> f64;
                fn gtk_widget_grab_focus(widget: *mut c_void);
            }
            let mut window = Window::new("scroll focus", (300, 200))?;
            let mut stack = Stack::new(Axis::Column)?;
            for i in 0..20 {
                stack.add(Button::new(&format!("button {i}"))?)?;
            }
            let last = Button::new("last")?;
            let l = last.handle();
            stack.add(last)?;
            let scroll = Shared::new(ScrollView::new()?.child(stack)?);
            window.set_content(scroll.clone())?;
            settle(&window);
            let adjustment = unsafe { gtk_scrolled_window_get_vadjustment(scroll.handle()) };
            assert_eq!(unsafe { gtk_adjustment_get_value(adjustment) }, 0.0);

            unsafe { gtk_widget_grab_focus(l) };
            settle(&window);
            assert!(unsafe { gtk_adjustment_get_value(adjustment) } > 0.0);
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::win32::rect;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;
        use std::ptr::null_mut;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
            fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
            fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
        }

        #[link(name = "gdi32")]
        unsafe extern "system" {
            fn GetObjectW(object: *mut c_void, size: i32, out: *mut c_void) -> i32;
        }

        const WM_GETFONT: u32 = 0x0031;
        const WM_SETFONT: u32 = 0x0030;
        const WM_DPICHANGED: u32 = 0x02E0;
        const GWL_STYLE: i32 = -16;

        #[test]
        fn wheel_steps_follow_the_scroll_setting() {
            unsafe extern "C" {
                fn ng_windows_wheel_step(
                    delta: i32,
                    lines: u32,
                    line: i32,
                    page: i32,
                    rest: *mut i32,
                ) -> i32;
            }
            let step = |delta, lines, rest: &mut i32| unsafe {
                ng_windows_wheel_step(delta, lines, 16, 200, rest)
            };
            let mut rest = 0;
            assert_eq!(step(-120, 3, &mut rest), 48);
            assert_eq!(step(120, 3, &mut rest), -48);
            assert_eq!(step(-120, u32::MAX, &mut rest), 200);
            assert_eq!(step(120, u32::MAX, &mut rest), -200);
            assert_eq!(step(-120, 40, &mut rest), 200);
            assert_eq!(step(-120, 0, &mut rest), 0);
            let mut moved = 0;
            for _ in 0..120 {
                moved += step(-1, 3, &mut rest);
            }
            assert_eq!(moved, 48);
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_scroll_view_scrolls_tall_content() -> AureaResult<()> {
            const WM_VSCROLL: u32 = 0x0115;
            const SB_PAGEDOWN: usize = 3;
            const SB_BOTTOM: usize = 7;
            let mut window = Window::new("scroll", (300, 200))?;
            let mut stack = Stack::new(Axis::Column)?;
            for i in 0..40 {
                stack.add(Label::new(&format!("row {i}"))?)?;
            }
            let content = stack.handle();
            let scroll = Shared::new(ScrollView::new()?.child(stack)?);
            window.set_content(scroll.clone())?;
            let s = scroll.handle();
            let (view, top) = (rect(s), rect(content));
            assert_eq!(top.top, view.top);
            assert!(top.bottom - top.top > 4 * (view.bottom - view.top));

            unsafe { SendMessageW(s, WM_VSCROLL, SB_PAGEDOWN, 0) };
            assert!(rect(content).top < view.top);
            unsafe { SendMessageW(s, WM_VSCROLL, SB_BOTTOM, 0) };
            assert_eq!(rect(content).bottom, view.bottom);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_dpi_change_relays_out_scrolled_content() -> AureaResult<()> {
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
            let mut window = Window::new("dpi scroll", (300, 200))?;
            let mut stack = Stack::new(Axis::Column)?;
            let mut labels = Vec::new();
            for i in 0..10 {
                let label = Label::new(&format!("row {i}"))?;
                labels.push(label.handle());
                stack.add(label)?;
            }
            let content = stack.handle();
            window.set_content(Shared::new(ScrollView::new()?.child(stack)?))?;
            let height = |h| rect(h).bottom - rect(h).top;
            let before = height(content);

            let mut logfont = [0i32; 23];
            unsafe {
                let font = SendMessageW(labels[0], WM_GETFONT, 0, 0) as *mut c_void;
                GetObjectW(font, 92, logfont.as_mut_ptr().cast());
            }
            let three_times = -3 * logfont[0].abs();
            let big = unsafe {
                CreateFontW(
                    three_times,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                )
            };
            for label in labels {
                unsafe { SendMessageW(label, WM_SETFONT, big as usize, 0) };
            }
            let root = window.handle();
            let mut at = rect(root);
            unsafe { SendMessageW(root, WM_DPICHANGED, 0x0060_0060, (&raw mut at) as isize) };
            assert!(height(content) > before);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_scroll_view_reveals_the_focused_control() -> AureaResult<()> {
            let mut window = Window::new("scroll focus", (300, 200))?;
            let mut stack = Stack::new(Axis::Column)?;
            for i in 0..20 {
                stack.add(Button::new(&format!("button {i}"))?)?;
            }
            let last = Button::new("last")?;
            let l = last.handle();
            stack.add(last)?;
            let scroll = Shared::new(ScrollView::new()?.child(stack)?);
            window.set_content(scroll.clone())?;
            let view = rect(scroll.handle());
            assert!(rect(l).top > view.bottom);

            window.show();
            unsafe { SetFocus(l) };
            for _ in 0..5 {
                window.poll_events();
            }
            assert!(rect(l).top >= view.top && rect(l).bottom <= view.bottom);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_scroll_bar_shows_by_policy() -> AureaResult<()> {
            const WS_VSCROLL: isize = 0x0020_0000;
            let mut window = Window::new("scroll policy", (300, 400))?;
            let scroll = Shared::new(ScrollView::new()?.child(Label::new("short")?)?);
            window.set_content(scroll.clone())?;
            let s = scroll.handle();
            let bar = || unsafe { GetWindowLongPtrW(s, GWL_STYLE) } & WS_VSCROLL != 0;
            assert!(!bar());
            scroll.borrow_mut().set_scrollbar(ScrollbarPolicy::Always)?;
            assert!(bar());
            scroll.borrow_mut().set_scrollbar(ScrollbarPolicy::Auto)?;
            assert!(!bar());

            let mut stack = Stack::new(Axis::Column)?;
            for i in 0..40 {
                stack.add(Label::new(&format!("row {i}"))?)?;
            }
            scroll.borrow_mut().set_content(stack)?;
            assert!(bar());
            Ok(())
        }
    }
}
