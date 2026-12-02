use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::any::Any;
use std::boxed::Box as StdBox;
use std::os::raw::c_void;

/// When a [`ScrollView`] shows its scroll bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollbarPolicy {
    /// Only while the content overflows.
    #[default]
    Auto,
    /// Always; disabled while the content fits, so the width never changes.
    Always,
}

/// A native container that scrolls one content element vertically.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::{Label, ScrollView};
///
/// let mut scroll = ScrollView::with_content(Label::new("A long page")?)?;
/// scroll.set_content(Label::new("Replaced")?)?;
/// # Ok(())
/// # }
/// ```
pub struct ScrollView {
    handle: NativeElement,
    content: Option<StdBox<dyn Any>>,
}

impl ScrollView {
    /// An empty scroll view.
    pub fn new() -> AureaResult<Self> {
        let handle = unsafe { ng_platform_create_scroll_view() };
        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(Self {
            handle: NativeElement::new(handle),
            content: None,
        })
    }

    /// A scroll view showing `content`.
    pub fn with_content<E: Element + 'static>(content: E) -> AureaResult<Self> {
        let mut scroll = Self::new()?;
        scroll.set_content(content)?;
        Ok(scroll)
    }

    /// Replaces the content; the old content is destroyed.
    pub fn set_content<E: Element + 'static>(&mut self, content: E) -> AureaResult<()> {
        let result =
            unsafe { ng_platform_scroll_view_set_content(self.handle.handle(), content.handle()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        content.released_to_parent();
        self.content = Some(StdBox::new(content));
        Ok(())
    }

    /// Sets when the scroll bar shows.
    pub fn set_scrollbar(&mut self, policy: ScrollbarPolicy) -> AureaResult<()> {
        let code = match policy {
            ScrollbarPolicy::Auto => NG_SCROLLBAR_AUTO,
            ScrollbarPolicy::Always => NG_SCROLLBAR_ALWAYS,
        };
        let result = unsafe { ng_platform_scroll_view_set_scrollbar(self.handle.handle(), code) };
        status("ScrollView::set_scrollbar", result)
    }
}

impl Element for ScrollView {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {}
}

#[cfg(test)]
mod scroll_view_tests {
    use crate::{AureaResult, Window};

    #[test]
    #[ignore = "creates native elements; run with --ignored"]
    fn a_scroll_view_replaces_its_content() -> AureaResult<()> {
        use crate::elements::{Label, ScrollView};

        let _window = Window::new("scroll ownership", 300, 200)?;

        let mut scroll = ScrollView::with_content(Label::new("first")?)?;
        scroll.set_content(Label::new("second")?)?;
        drop(scroll);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::gtk::settle;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::{c_int, c_void};

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_scroll_view_scrolls_tall_content() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_scrolled_window_get_vadjustment(scroll: *mut c_void) -> *mut c_void;
                fn gtk_adjustment_get_upper(adjustment: *mut c_void) -> f64;
                fn gtk_adjustment_get_page_size(adjustment: *mut c_void) -> f64;
            }
            let mut window = Window::new("scroll", 300, 200)?;
            let mut stack = Stack::new(Orientation::Vertical)?;
            for i in 0..40 {
                stack.add(Label::new(&format!("row {i}"))?)?;
            }
            let scroll = Shared::new(ScrollView::with_content(stack)?);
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
        fn a_scroll_bar_follows_its_policy() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_scrolled_window_get_policy(
                    scroll: *mut c_void,
                    h: *mut c_int,
                    v: *mut c_int,
                );
            }
            const GTK_POLICY_ALWAYS: c_int = 0;
            const GTK_POLICY_AUTOMATIC: c_int = 1;
            let _window = Window::new("scroll policy", 300, 200)?;
            let mut scroll = ScrollView::with_content(Label::new("short")?)?;
            let vertical = |scroll: &ScrollView| {
                let (mut h, mut v) = (0, 0);
                unsafe { gtk_scrolled_window_get_policy(scroll.handle(), &raw mut h, &raw mut v) };
                v
            };
            assert_eq!(vertical(&scroll), GTK_POLICY_AUTOMATIC);
            scroll.set_scrollbar(ScrollbarPolicy::Always)?;
            assert_eq!(vertical(&scroll), GTK_POLICY_ALWAYS);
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
            let mut window = Window::new("scroll focus", 300, 200)?;
            let mut stack = Stack::new(Orientation::Vertical)?;
            for i in 0..20 {
                stack.add(Button::new(&format!("button {i}"))?)?;
            }
            let last = Button::new("last")?;
            let l = last.handle();
            stack.add(last)?;
            let scroll = Shared::new(ScrollView::with_content(stack)?);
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
            let mut window = Window::new("scroll", 300, 200)?;
            let mut stack = Stack::new(Orientation::Vertical)?;
            for i in 0..40 {
                stack.add(Label::new(&format!("row {i}"))?)?;
            }
            let content = stack.handle();
            let scroll = Shared::new(ScrollView::with_content(stack)?);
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
            let mut window = Window::new("dpi scroll", 300, 200)?;
            let mut stack = Stack::new(Orientation::Vertical)?;
            let mut labels = Vec::new();
            for i in 0..10 {
                let label = Label::new(&format!("row {i}"))?;
                labels.push(label.handle());
                stack.add(label)?;
            }
            let content = stack.handle();
            window.set_content(Shared::new(ScrollView::with_content(stack)?))?;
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
            let mut window = Window::new("scroll focus", 300, 200)?;
            let mut stack = Stack::new(Orientation::Vertical)?;
            for i in 0..20 {
                stack.add(Button::new(&format!("button {i}"))?)?;
            }
            let last = Button::new("last")?;
            let l = last.handle();
            stack.add(last)?;
            let scroll = Shared::new(ScrollView::with_content(stack)?);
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
            let mut window = Window::new("scroll policy", 300, 400)?;
            let scroll = Shared::new(ScrollView::with_content(Label::new("short")?)?);
            window.set_content(scroll.clone())?;
            let s = scroll.handle();
            let bar = || unsafe { GetWindowLongPtrW(s, GWL_STYLE) } & WS_VSCROLL != 0;
            assert!(!bar());
            scroll.borrow_mut().set_scrollbar(ScrollbarPolicy::Always)?;
            assert!(bar());
            scroll.borrow_mut().set_scrollbar(ScrollbarPolicy::Auto)?;
            assert!(!bar());

            let mut stack = Stack::new(Orientation::Vertical)?;
            for i in 0..40 {
                stack.add(Label::new(&format!("row {i}"))?)?;
            }
            scroll.borrow_mut().set_content(stack)?;
            assert!(bar());
            Ok(())
        }
    }
}
