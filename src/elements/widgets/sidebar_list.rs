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

    /// Returns the index of the selected item.
    pub fn get_selected(&self) -> i32 {
        unsafe { ng_platform_sidebar_list_get_selected(self.handle.handle()) }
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
