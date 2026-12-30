//! Sidebar list for VS Code or Finder style sidebars.

use super::{c_index, picked};
use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::registry::elements::{
    next_sidebar_id, register_sidebar_callback, unregister_sidebar_callback,
};
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;

/// A list of items under section headers, one item selected. Indices count items only, not
/// headers.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::SidebarList;
///
/// let mut sidebar = SidebarList::new()?
///     .section("Library")?
///     .item("Recent", 1)?
///     .initial_selected(0)?
///     .on_select(|index| println!("item {index}"))?;
/// sidebar.set_selected(None)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct SidebarList {
    handle: NativeElement,
    id: u32,
}

impl SidebarList {
    /// An empty list. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let id = next_sidebar_id();

        let handle = unsafe { ng_platform_create_sidebar_list(id) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_sidebar_list_invalidate(h) }),
            id,
        })
    }

    /// Builder form of [`Self::add_section`].
    pub fn section(mut self, title: &str) -> AureaResult<Self> {
        self.add_section(title)?;
        Ok(self)
    }

    /// Builder form of [`Self::add_item`].
    pub fn item(mut self, title: &str, indent: u8) -> AureaResult<Self> {
        self.add_item(title, indent)?;
        Ok(self)
    }

    /// Builder form of [`Self::add_items`] at indent 0.
    pub fn items<I, S>(mut self, items: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.add_items(items, 0)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_selected`]. Add the items first.
    pub fn initial_selected(mut self, index: usize) -> AureaResult<Self> {
        self.set_selected(Some(index))?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_select`], which a widget already made takes.
    pub fn on_select(mut self, handler: impl Fn(usize) + 'static) -> AureaResult<Self> {
        self.set_on_select(handler)?;
        Ok(self)
    }

    /// Calls `handler` with the item the user selects, in place of the one before.
    /// [`Self::set_selected`] does not call it.
    pub fn set_on_select(&mut self, handler: impl Fn(usize) + 'static) -> AureaResult<()> {
        register_sidebar_callback(self.id, move |index| {
            if let Some(index) = picked(index) {
                handler(index);
            }
        });
        Ok(())
    }

    /// A sidebar that calls `on_selected` with the selected index.
    #[deprecated(since = "0.2.0", note = "use `SidebarList::new()?.on_select(f)`")]
    pub fn with_callback<F>(on_selected: F) -> AureaResult<Self>
    where
        F: Fn(i32) + 'static,
    {
        let sidebar = Self::new()?;
        register_sidebar_callback(sidebar.id, on_selected);
        Ok(sidebar)
    }

    /// A sidebar holding `items` at indent 0.
    #[deprecated(since = "0.2.0", note = "use `SidebarList::new()?.items(..)`")]
    pub fn with_items<I, S>(items: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new()?.items(items)
    }

    /// Appends a section header. Errors on a title with a NUL.
    pub fn add_section(&mut self, title: &str) -> AureaResult<()> {
        let title = c_title(title)?;
        let result =
            unsafe { ng_platform_sidebar_list_add_section(self.handle.live()?, title.as_ptr()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Appends one item, `indent` steps in. Errors on a title with a NUL.
    pub fn add_item(&mut self, title: &str, indent: u8) -> AureaResult<()> {
        let title = c_title(title)?;
        let result = unsafe {
            ng_platform_sidebar_list_add_item(
                self.handle.live()?,
                title.as_ptr(),
                i32::from(indent),
            )
        };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Appends items at one indent, stopping at the first that fails.
    pub fn add_items<I, S>(&mut self, items: I, indent: u8) -> AureaResult<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for item in items {
            self.add_item(item.as_ref(), indent)?;
        }
        Ok(())
    }

    /// Selects the item at `index`, or nothing. Errors when there is no such item.
    pub fn set_selected(&mut self, index: Option<usize>) -> AureaResult<()> {
        let index = match index {
            Some(index) => c_index(index)?,
            None => -1,
        };
        let result = unsafe { ng_platform_sidebar_list_set_selected(self.handle.live()?, index) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// The selected item, or `None` when nothing is selected.
    pub fn selected(&self) -> Option<usize> {
        picked(unsafe { ng_platform_sidebar_list_get_selected(self.handle.handle()) })
    }

    /// See [`selected`](Self::selected). `-1` is nothing.
    #[deprecated(since = "0.2.0", note = "use `selected`")]
    pub fn get_selected(&self) -> i32 {
        unsafe { ng_platform_sidebar_list_get_selected(self.handle.handle()) }
    }

    /// Removes all sections and items.
    pub fn clear(&mut self) -> AureaResult<()> {
        let result = unsafe { ng_platform_sidebar_list_clear(self.handle.live()?) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }
}

impl Element for SidebarList {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

impl Drop for SidebarList {
    fn drop(&mut self) {
        unregister_sidebar_callback(self.id);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod tests {
    use super::*;

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::gtk::tabs;
        use crate::elements::widgets::tests::recorder;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::{c_int, c_void};

        unsafe extern "C" {
            fn gtk_widget_get_visible(widget: *mut c_void) -> c_int;
            fn gtk_list_box_select_row(list: *mut c_void, row: *mut c_void);
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn a_sidebar_shows_rows_and_reports_the_user() -> AureaResult<()> {
            let mut window = Window::new("sidebar", (400, 300))?;
            let (picked, on_pick) = recorder();
            let list = Shared::new(SidebarList::new()?.on_select(on_pick)?);
            list.borrow_mut().add_section("Machines")?;
            list.borrow_mut().add_item("one", 0)?;
            let mut root = Stack::new(Axis::Column)?;
            root.add_weighted(list.clone(), 1.0)?;
            window.set_content(root)?;
            list.borrow_mut().add_item("late", 0)?;
            let rows = tabs(list.handle());
            let shown = |w: *mut c_void| unsafe { gtk_widget_get_visible(w) } != 0;
            assert!(
                rows.iter().all(|&r| shown(r) && shown(tabs(r)[0])),
                "rows hidden"
            );

            list.borrow_mut().set_selected(Some(1))?;
            assert!(picked.borrow().is_empty());
            assert!(list.borrow_mut().set_selected(Some(2)).is_err());
            unsafe { gtk_list_box_select_row(list.handle(), rows[1]) };
            assert_eq!(*picked.borrow(), [0]);
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::recorder;
        use crate::elements::widgets::tests::win32::rect;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const GW_CHILD: u32 = 5;
        const WM_COMMAND: u32 = 0x0111;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_sidebar_shows_its_selection() -> AureaResult<()> {
            let mut window = Window::new("sidebar", (400, 300))?;
            let (picked, on_pick) = recorder();
            let list = Shared::new(SidebarList::new()?.on_select(on_pick)?);
            list.borrow_mut().add_section("Machines")?;
            list.borrow_mut().add_items(["one", "two", "three"], 0)?;
            let mut root = Stack::new(Axis::Column)?;
            root.add_weighted(list.clone(), 1.0)?;
            window.set_content(root)?;

            const LB_SETCURSEL: u32 = 0x0186;
            const LB_GETCURSEL: u32 = 0x0188;
            const LBN_SELCHANGE: usize = 1;
            let rows = unsafe { GetWindow(list.handle(), GW_CHILD) };
            let row = || unsafe { SendMessageW(rows, LB_GETCURSEL, 0, 0) };
            list.borrow_mut().set_selected(Some(1))?;
            assert_eq!(row(), 2, "item 1 sits under the section");
            assert!(list.borrow_mut().set_selected(Some(3)).is_err());
            let click = |r: usize| unsafe {
                SendMessageW(rows, LB_SETCURSEL, r, 0);
                SendMessageW(
                    list.handle(),
                    WM_COMMAND,
                    LBN_SELCHANGE << 16,
                    rows as isize,
                );
            };
            click(3);
            assert_eq!(*picked.borrow(), [2]);
            assert_eq!(list.borrow().selected(), Some(2));
            click(0);
            assert_eq!(row(), 3, "a section took the selection");
            assert_eq!(*picked.borrow(), [2]);
            let (inner, all) = (rect(rows), rect(list.handle()));
            assert_eq!(inner.right - inner.left, all.right - all.left);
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
    fn nothing_selected_round_trips() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        let mut list = SidebarList::new()?.items(["a", "b"])?;
        assert_eq!(list.selected(), None);
        list.set_selected(Some(1))?;
        assert_eq!(list.selected(), Some(1));
        list.set_selected(None)?;
        assert_eq!(list.selected(), None);
        assert!(list.set_selected(Some(2)).is_err());
        assert!(list.set_selected(Some(usize::MAX)).is_err());
        assert_eq!(list.selected(), None);
        Ok(())
    }
}

opaque_debug! {
    [] SidebarList, "SidebarList" { handle }
}
