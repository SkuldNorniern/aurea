//! Sidebar list element for VS Code / Finder style sidebars.

use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::registry::elements::{
    next_sidebar_id, register_sidebar_callback, unregister_sidebar_callback,
};
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::os::raw::c_void;

/// A sidebar list of sections and indented items with a selection.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::SidebarList;
///
/// let mut sidebar = SidebarList::with_callback(|index| println!("row {index}"))?;
/// sidebar.add_section("Library")?;
/// sidebar.add_item("Recent", 1)?;
/// sidebar.set_selected(1)?;
/// # Ok(())
/// # }
/// ```
pub struct SidebarList {
    handle: NativeElement,
    _id: u32,
}

impl SidebarList {
    /// Create a sidebar list with no selection callback.
    pub fn new() -> AureaResult<Self> {
        Self::with_callback(|_| {})
    }

    /// Create a sidebar list that calls `on_selected` with the selected index.
    pub fn with_callback<F>(on_selected: F) -> AureaResult<Self>
    where
        F: Fn(i32) + 'static,
    {
        let id = next_sidebar_id();

        let handle = unsafe { ng_platform_create_sidebar_list(id) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        register_sidebar_callback(id, on_selected);

        Ok(Self {
            handle: NativeElement::new(handle),
            _id: id,
        })
    }

    /// Create a sidebar list and fill it with top-level items.
    pub fn with_items<I, S>(items: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut sidebar = Self::new()?;
        sidebar.add_items(items, 0)?;
        Ok(sidebar)
    }

    /// Append a section header with the given title.
    pub fn add_section(&mut self, title: &str) -> AureaResult<()> {
        let title = c_title(title)?;
        let result =
            unsafe { ng_platform_sidebar_list_add_section(self.handle.handle(), title.as_ptr()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Append one item with the given title at an indent level.
    pub fn add_item(&mut self, title: &str, indent: i32) -> AureaResult<()> {
        let title = c_title(title)?;
        let result = unsafe {
            ng_platform_sidebar_list_add_item(self.handle.handle(), title.as_ptr(), indent)
        };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Add multiple items using the same indent level.
    pub fn add_items<I, S>(&mut self, items: I, indent: i32) -> AureaResult<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for item in items {
            self.add_item(item.as_ref(), indent)?;
        }
        Ok(())
    }

    /// Select the item at the given index. Section headers are not counted.
    pub fn set_selected(&mut self, index: i32) -> AureaResult<()> {
        let result = unsafe { ng_platform_sidebar_list_set_selected(self.handle.handle(), index) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// The index of the selected item.
    pub fn selected(&self) -> i32 {
        unsafe { ng_platform_sidebar_list_get_selected(self.handle.handle()) }
    }

    /// See [`selected`](Self::selected).
    #[deprecated(note = "use `selected`")]
    pub fn get_selected(&self) -> i32 {
        self.selected()
    }

    /// Remove all sections and items.
    pub fn clear(&mut self) -> AureaResult<()> {
        let result = unsafe { ng_platform_sidebar_list_clear(self.handle.handle()) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }
}

impl Element for SidebarList {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {
        unsafe {
            ng_platform_sidebar_list_invalidate(self.handle.handle());
        }
    }
}

impl Drop for SidebarList {
    fn drop(&mut self) {
        unregister_sidebar_callback(self._id);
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
            let list = Shared::new(SidebarList::with_callback(on_pick)?);
            list.borrow_mut().add_section("Machines")?;
            list.borrow_mut().add_item("one", 0)?;
            let mut root = Stack::new(Orientation::Vertical)?;
            root.add_weighted(list.clone(), 1.0)?;
            window.set_content(root)?;
            list.borrow_mut().add_item("late", 0)?;
            let rows = tabs(list.handle());
            let shown = |w: *mut c_void| unsafe { gtk_widget_get_visible(w) } != 0;
            assert!(
                rows.iter().all(|&r| shown(r) && shown(tabs(r)[0])),
                "rows hidden"
            );

            list.borrow_mut().set_selected(1)?;
            assert!(picked.borrow().is_empty());
            assert!(list.borrow_mut().set_selected(2).is_err());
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
            let list = Shared::new(SidebarList::with_callback(on_pick)?);
            list.borrow_mut().add_section("Machines")?;
            list.borrow_mut().add_items(["one", "two", "three"], 0)?;
            let mut root = Stack::new(Orientation::Vertical)?;
            root.add_weighted(list.clone(), 1.0)?;
            window.set_content(root)?;

            const LB_SETCURSEL: u32 = 0x0186;
            const LB_GETCURSEL: u32 = 0x0188;
            const LBN_SELCHANGE: usize = 1;
            let rows = unsafe { GetWindow(list.handle(), GW_CHILD) };
            let row = || unsafe { SendMessageW(rows, LB_GETCURSEL, 0, 0) };
            list.borrow_mut().set_selected(1)?;
            assert_eq!(row(), 2, "item 1 sits under the section");
            assert!(list.borrow_mut().set_selected(3).is_err());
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
            assert_eq!(list.borrow().selected(), 2);
            click(0);
            assert_eq!(row(), 3, "a section took the selection");
            assert_eq!(*picked.borrow(), [2]);
            let (inner, all) = (rect(rows), rect(list.handle()));
            assert_eq!(inner.right - inner.left, all.right - all.left);
            Ok(())
        }
    }
}
