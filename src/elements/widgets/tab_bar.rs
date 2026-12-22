//! Tab bar element with selectable tabs and drag-to-detach support.

use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::registry::elements::{next_tab_id, register_tab_callbacks, unregister_tab_callbacks};
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::os::raw::c_void;

/// A row of selectable tabs.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::TabBar;
///
/// let mut tabs = TabBar::with_tabs(["General", "Advanced"])?;
/// tabs.add_tab("About")?;
/// tabs.set_selected(2)?;
/// # Ok(())
/// # }
/// ```
pub struct TabBar {
    handle: NativeElement,
    _id: u32,
}

impl TabBar {
    /// Create a tab bar with no callbacks.
    pub fn new() -> AureaResult<Self> {
        Self::with_callbacks(|_| {}, |_| {})
    }

    /// Create a tab bar with selection and detach callbacks. `on_detach` gets the index of a tab
    /// dragged off the bar. It never fires on iOS.
    pub fn with_callbacks<F, G>(on_selected: F, on_detach: G) -> AureaResult<Self>
    where
        F: Fn(i32) + 'static,
        G: Fn(i32) + 'static,
    {
        let id = next_tab_id();

        let handle = unsafe { ng_platform_create_tab_bar(id) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        register_tab_callbacks(id, on_selected, on_detach);

        Ok(Self {
            handle: NativeElement::new(handle),
            _id: id,
        })
    }

    /// Create a tab bar and populate it with initial tabs.
    pub fn with_tabs<I, S>(titles: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut bar = Self::new()?;
        bar.add_tabs(titles)?;
        Ok(bar)
    }

    /// Create a tab bar with callbacks and initial tabs.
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
        let mut bar = Self::with_callbacks(on_selected, on_detach)?;
        bar.add_tabs(titles)?;
        Ok(bar)
    }

    /// Append one tab with the given title.
    pub fn add_tab(&mut self, title: &str) -> AureaResult<()> {
        let title = c_title(title)?;
        let result = unsafe { ng_platform_tab_bar_add_tab(self.handle.handle(), title.as_ptr()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Add multiple tabs in order.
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

    /// Remove the tab at the given index.
    pub fn remove_tab(&mut self, index: i32) -> AureaResult<()> {
        let result = unsafe { ng_platform_tab_bar_remove_tab(self.handle.handle(), index) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Select the tab at the given index.
    pub fn set_selected(&mut self, index: i32) -> AureaResult<()> {
        let result = unsafe { ng_platform_tab_bar_set_selected(self.handle.handle(), index) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// The index of the selected tab.
    pub fn selected(&self) -> i32 {
        unsafe { ng_platform_tab_bar_get_selected(self.handle.handle()) }
    }

    /// See [`selected`](Self::selected).
    #[deprecated(note = "use `selected`")]
    pub fn get_selected(&self) -> i32 {
        self.selected()
    }
}

impl Element for TabBar {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {
        unsafe {
            ng_platform_tab_bar_invalidate(self.handle.handle());
        }
    }
}

impl Drop for TabBar {
    fn drop(&mut self) {
        unregister_tab_callbacks(self._id);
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
            let bar = Shared::new(TabBar::with_callbacks_and_tabs(
                move |i| seen.borrow_mut().push(i),
                |_| {},
                ["General", "System", "Storage"],
            )?);
            let mut root = Stack::new(Orientation::Vertical)?;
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
            assert_eq!(bar.borrow().selected(), 0);
            assert_eq!(active(handle), [true, false]);
            assert!(bar.borrow_mut().remove_tab(5).is_err());
            assert!(bar.borrow_mut().set_selected(-1).is_err());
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

        type Picked = Rc<RefCell<Vec<i32>>>;

        fn tabs_in(window: &mut Window) -> AureaResult<(Shared<TabBar>, Picked)> {
            let picked = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&picked);
            let tabs = Shared::new(TabBar::with_callbacks_and_tabs(
                move |i| seen.borrow_mut().push(i),
                |_| {},
                ["General", "System", "Storage"],
            )?);
            let mut root = Stack::new(Orientation::Vertical)?;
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
            assert_eq!(tabs.borrow().selected(), 0);
            tabs.borrow_mut().set_selected(2)?;
            assert_eq!(tabs.borrow().selected(), 2);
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
            assert_eq!(tabs.borrow().selected(), 0, "System moved to 0");
            assert_eq!(native_text(tab(&tabs, 0)), "System");
            assert!(checked(&tabs, 0));
            assert!(tabs.borrow_mut().remove_tab(5).is_err());
            assert!(tabs.borrow_mut().set_selected(-1).is_err());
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
