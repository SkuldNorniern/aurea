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

    /// Returns the index of the selected tab.
    pub fn get_selected(&self) -> i32 {
        unsafe { ng_platform_tab_bar_get_selected(self.handle.handle()) }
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
