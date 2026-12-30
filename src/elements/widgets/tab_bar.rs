//! Tab bar with selectable tabs and drag to detach.

use super::{Handler, c_index, call, picked, put};
use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::registry::elements::{next_tab_id, register_tab_callbacks, unregister_tab_callbacks};
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;
use std::rc::Rc;

/// A row of tabs, one selected.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::TabBar;
///
/// let mut tabs = TabBar::new()?
///     .tabs(["General", "Advanced"])?
///     .initial_selected(1)?
///     .on_select(|index| println!("tab {index}"))?
///     .on_detach(|index| println!("dragged off: {index}"))?;
/// tabs.add_tab("About")?;
/// tabs.set_selected(2)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct TabBar {
    handle: NativeElement,
    id: u32,
    on_select: Handler<usize>,
    on_detach: Handler<usize>,
}

/// The native side reports an index; a negative one says nothing.
fn report(handler: &Handler<usize>) -> impl Fn(i32) + 'static {
    let handler = Rc::clone(handler);
    move |index| {
        if let Some(index) = picked(index) {
            call(&handler, index);
        }
    }
}

/// `handler` of an old constructor, which takes the index as the native side reports it.
fn with_c_index(handler: impl Fn(i32) + 'static) -> impl Fn(usize) + 'static {
    move |index| {
        if let Ok(index) = i32::try_from(index) {
            handler(index);
        }
    }
}

impl TabBar {
    /// An empty tab bar. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let id = next_tab_id();

        let handle = unsafe { ng_platform_create_tab_bar(id) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        let on_select: Handler<usize> = Handler::default();
        let on_detach: Handler<usize> = Handler::default();
        register_tab_callbacks(id, report(&on_select), report(&on_detach));

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_tab_bar_invalidate(h) }),
            id,
            on_select,
            on_detach,
        })
    }

    /// Builder form of [`Self::add_tabs`].
    pub fn tabs<I, S>(mut self, titles: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.add_tabs(titles)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_selected`]. Add the tabs first.
    pub fn initial_selected(mut self, index: usize) -> AureaResult<Self> {
        self.set_selected(index)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_select`], which a widget already made takes.
    pub fn on_select(mut self, handler: impl Fn(usize) + 'static) -> AureaResult<Self> {
        self.set_on_select(handler)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_detach`], which a widget already made takes.
    pub fn on_detach(mut self, handler: impl Fn(usize) + 'static) -> AureaResult<Self> {
        self.set_on_detach(handler)?;
        Ok(self)
    }

    /// Calls `handler` with the tab the user picks, in place of the one before.
    pub fn set_on_select(&mut self, handler: impl Fn(usize) + 'static) -> AureaResult<()> {
        put(&self.on_select, handler);
        Ok(())
    }

    /// Calls `handler` with the tab the user drags off the bar, in place of the one before. It
    /// never fires on iOS.
    pub fn set_on_detach(&mut self, handler: impl Fn(usize) + 'static) -> AureaResult<()> {
        put(&self.on_detach, handler);
        Ok(())
    }

    /// A tab bar with selection and detach callbacks.
    #[deprecated(
        since = "0.2.0",
        note = "use `TabBar::new()?.on_select(f)?.on_detach(g)`"
    )]
    pub fn with_callbacks<F, G>(on_selected: F, on_detach: G) -> AureaResult<Self>
    where
        F: Fn(i32) + 'static,
        G: Fn(i32) + 'static,
    {
        Self::new()?
            .on_select(with_c_index(on_selected))?
            .on_detach(with_c_index(on_detach))
    }

    /// A tab bar holding `titles`.
    #[deprecated(since = "0.2.0", note = "use `TabBar::new()?.tabs(..)`")]
    pub fn with_tabs<I, S>(titles: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new()?.tabs(titles)
    }

    /// A tab bar with callbacks and tabs.
    #[deprecated(
        since = "0.2.0",
        note = "use `TabBar::new()?.tabs(..)?.on_select(f)?.on_detach(g)`"
    )]
    pub fn with_callbacks_and_tabs<F, G, I, S>(
        on_selected: F,
        on_detach: G,
        titles: I,
    ) -> AureaResult<Self>
    where
        F: Fn(i32) + 'static,
        G: Fn(i32) + 'static,
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        #[allow(deprecated)]
        Self::with_callbacks(on_selected, on_detach)?.tabs(titles)
    }

    /// Appends one tab. Errors on a title with a NUL.
    pub fn add_tab(&mut self, title: &str) -> AureaResult<()> {
        let title = c_title(title)?;
        let result = unsafe { ng_platform_tab_bar_add_tab(self.handle.live()?, title.as_ptr()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Appends tabs in order, stopping at the first that fails.
    pub fn add_tabs<I, S>(&mut self, titles: I) -> AureaResult<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for title in titles {
            self.add_tab(title.as_ref())?;
        }
        Ok(())
    }

    /// Removes the tab at `index`. Errors when there is none.
    pub fn remove_tab(&mut self, index: usize) -> AureaResult<()> {
        let index = c_index(index)?;
        let result = unsafe { ng_platform_tab_bar_remove_tab(self.handle.live()?, index) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Selects the tab at `index`; the select handler does not hear it. Errors when there is no
    /// such tab.
    pub fn set_selected(&mut self, index: usize) -> AureaResult<()> {
        let index = c_index(index)?;
        let result = unsafe { ng_platform_tab_bar_set_selected(self.handle.live()?, index) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// The selected tab, or `None` with no tabs.
    pub fn selected(&self) -> Option<usize> {
        picked(unsafe { ng_platform_tab_bar_get_selected(self.handle.handle()) })
    }

    /// See [`selected`](Self::selected). `-1` is nothing.
    #[deprecated(since = "0.2.0", note = "use `selected`")]
    pub fn get_selected(&self) -> i32 {
        unsafe { ng_platform_tab_bar_get_selected(self.handle.handle()) }
    }
}

impl Element for TabBar {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

impl Drop for TabBar {
    fn drop(&mut self) {
        unregister_tab_callbacks(self.id);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod tests {
    use super::*;

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::gtk::tabs;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::cell::RefCell;
        use std::os::raw::{c_int, c_void};
        use std::rc::Rc;

        unsafe extern "C" {
            fn gtk_toggle_button_get_active(button: *mut c_void) -> c_int;
            fn gtk_button_clicked(button: *mut c_void);
        }

        fn active(bar: *mut c_void) -> Vec<bool> {
            tabs(bar)
                .into_iter()
                .map(|b| unsafe { gtk_toggle_button_get_active(b) } != 0)
                .collect()
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn tab_bar_tracks_its_selection() -> AureaResult<()> {
            let picked = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&picked);
            let mut window = Window::new("tabs", (600, 300))?;
            let bar = Shared::new(
                TabBar::new()?
                    .tabs(["General", "System", "Storage"])?
                    .on_select(move |i| seen.borrow_mut().push(i))?,
            );
            let mut root = Stack::new(Axis::Column)?;
            root.add(bar.clone())?;
            window.set_content(root)?;
            let handle = bar.handle();

            bar.borrow_mut().set_selected(2)?;
            assert_eq!(active(handle), [false, false, true]);
            unsafe { gtk_button_clicked(tabs(handle)[2]) };
            assert_eq!(
                active(handle),
                [false, false, true],
                "clicking the open tab closed it"
            );
            unsafe { gtk_button_clicked(tabs(handle)[1]) };
            assert_eq!(*picked.borrow(), [1]);

            bar.borrow_mut().remove_tab(0)?;
            assert_eq!(bar.borrow().selected(), Some(0));
            assert_eq!(active(handle), [true, false]);
            assert!(bar.borrow_mut().remove_tab(5).is_err());
            assert!(bar.borrow_mut().set_selected(2).is_err());
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::win32::{accessible, native_text, rect};
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::cell::RefCell;
        use std::os::raw::c_void;
        use std::rc::Rc;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetDlgItem(hwnd: *mut c_void, id: i32) -> *mut c_void;
            fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const BM_GETCHECK: u32 = 0x00F0;
        const BM_CLICK: u32 = 0x00F5;
        const GW_CHILD: u32 = 5;
        const GW_HWNDNEXT: u32 = 2;

        type Picked = Rc<RefCell<Vec<usize>>>;

        fn tabs_in(window: &mut Window) -> AureaResult<(Shared<TabBar>, Picked)> {
            let picked = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&picked);
            let tabs = Shared::new(
                TabBar::new()?
                    .tabs(["General", "System", "Storage"])?
                    .on_select(move |i| seen.borrow_mut().push(i))?,
            );
            let mut root = Stack::new(Axis::Column)?;
            root.add(tabs.clone())?;
            window.set_content(root)?;
            Ok((tabs, picked))
        }

        fn tab(bar: &Shared<TabBar>, i: i32) -> *mut c_void {
            unsafe { GetDlgItem(bar.handle(), 9000 + i) }
        }

        fn checked(bar: &Shared<TabBar>, i: i32) -> bool {
            unsafe { SendMessageW(tab(bar, i), BM_GETCHECK, 0, 0) == 1 }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn tab_bar_shows_its_selection() -> AureaResult<()> {
            let mut window = Window::new("tabs", (600, 300))?;
            let (tabs, picked) = tabs_in(&mut window)?;
            assert_eq!(tabs.borrow().selected(), Some(0));
            tabs.borrow_mut().set_selected(2)?;
            assert_eq!(tabs.borrow().selected(), Some(2));
            assert!(checked(&tabs, 2) && !checked(&tabs, 0));

            let (a, b, c) = (
                rect(tab(&tabs, 0)),
                rect(tab(&tabs, 1)),
                rect(tab(&tabs, 2)),
            );
            assert!(a.right <= b.left && b.right <= c.left, "tabs overlap");
            let bar = rect(tabs.handle());
            assert!(bar.bottom - bar.top >= 20, "tab bar has no height");

            unsafe { SendMessageW(tab(&tabs, 1), BM_CLICK, 0, 0) };
            assert_eq!(*picked.borrow(), [1]);
            assert!(checked(&tabs, 1) && !checked(&tabs, 2));
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn tab_bar_removes_tabs() -> AureaResult<()> {
            let mut window = Window::new("tabs", (600, 300))?;
            let (tabs, _) = tabs_in(&mut window)?;
            tabs.borrow_mut().set_selected(1)?;
            tabs.borrow_mut().remove_tab(0)?;
            assert_eq!(tabs.borrow().selected(), Some(0), "System moved to 0");
            assert_eq!(native_text(tab(&tabs, 0)), "System");
            assert!(checked(&tabs, 0));
            assert!(tabs.borrow_mut().remove_tab(5).is_err());
            assert!(tabs.borrow_mut().set_selected(2).is_err());
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn tabs_read_as_page_tabs() -> AureaResult<()> {
            const ROLE_SYSTEM_PAGETAB: i32 = 0x25;
            const ROLE_SYSTEM_PAGETABLIST: i32 = 0x3C;
            const STATE_SYSTEM_SELECTED: i32 = 0x2;
            const STATE_SYSTEM_CHECKED: i32 = 0x10;
            let mut window = Window::new("tabs", (400, 300))?;
            let mut tabs = TabBar::new()?;
            tabs.add_tab("One")?;
            tabs.add_tab("Two")?;
            let bar = tabs.handle();
            let tabs = Shared::new(tabs);
            window.set_content(tabs.clone())?;
            tabs.borrow_mut().set_selected(1)?;
            assert_eq!(accessible(bar).role, ROLE_SYSTEM_PAGETABLIST);
            let first = unsafe { GetWindow(bar, GW_CHILD) };
            let (one, two) = (
                accessible(first),
                accessible(unsafe { GetWindow(first, GW_HWNDNEXT) }),
            );
            assert_eq!((one.role, one.name.as_str()), (ROLE_SYSTEM_PAGETAB, "One"));
            assert_eq!(one.state & STATE_SYSTEM_SELECTED, 0);
            assert_eq!(
                two.state & (STATE_SYSTEM_SELECTED | STATE_SYSTEM_CHECKED),
                STATE_SYSTEM_SELECTED
            );
            Ok(())
        }
    }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(any(target_vendor = "apple", target_os = "android"))))]
mod selection {
    use super::*;
    use crate::Window;

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn an_index_past_the_tabs_is_an_error() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        let mut bar = TabBar::new()?;
        assert_eq!(bar.selected(), None);
        bar.add_tabs(["a", "b"])?;
        assert!(bar.set_selected(2).is_err());
        assert!(bar.remove_tab(2).is_err());
        assert!(bar.remove_tab(usize::MAX).is_err());
        bar.set_selected(1)?;
        assert_eq!(bar.selected(), Some(1));
        Ok(())
    }
}

opaque_debug! {
    [] TabBar, "TabBar" { handle }
}
