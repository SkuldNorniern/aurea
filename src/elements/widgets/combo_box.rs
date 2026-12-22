use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::Element;
use crate::ffi::c_text;
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::os::raw::c_void;

/// A drop-down list of text items with one selectable index.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::ComboBox;
///
/// let mut sizes = ComboBox::with_items_selected(["Small", "Medium", "Large"], 1)?;
/// sizes.on_change(|index| println!("picked {index}"))?;
/// sizes.add_item("Huge")?;
/// # Ok(())
/// # }
/// ```
pub struct ComboBox {
    handle: NativeElement,
    change: Option<CallbackWatch>,
}

impl ComboBox {
    /// Create an empty combo box.
    pub fn new() -> AureaResult<Self> {
        let handle = unsafe { ng_platform_create_combo_box() };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle),
            change: None,
        })
    }

    /// Calls `on_change` with the new index when the user picks an item; [`ComboBox::set_selected`]
    /// does not.
    pub fn on_change(&mut self, on_change: impl Fn(i32) + 'static) -> AureaResult<()> {
        let handle = self.handle.handle();
        self.change = None;
        self.change = Some(self.handle.watch_change(move || {
            on_change(unsafe { ng_platform_combo_box_get_selected(handle) });
        })?);
        Ok(())
    }

    /// Create a combo box and populate it with items.
    pub fn with_items<I, S>(items: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut combo = Self::new()?;
        combo.add_items(items)?;
        Ok(combo)
    }

    /// Create a combo box with items and a selected index.
    pub fn with_items_selected<I, S>(items: I, selected: i32) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut combo = Self::with_items(items)?;
        combo.set_selected(selected)?;
        Ok(combo)
    }

    /// Append one item to the list.
    pub fn add_item(&mut self, item: &str) -> AureaResult<()> {
        let item = c_text(item)?;
        let result = unsafe { ng_platform_combo_box_add_item(self.handle.handle(), item.as_ptr()) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Add multiple items in insertion order.
    pub fn add_items<I, S>(&mut self, items: I) -> AureaResult<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for item in items {
            self.add_item(item.as_ref())?;
        }
        Ok(())
    }

    /// Select the item at the given index.
    pub fn set_selected(&mut self, index: i32) -> AureaResult<()> {
        let result = unsafe { ng_platform_combo_box_set_selected(self.handle.handle(), index) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// The index of the selected item.
    pub fn selected(&self) -> i32 {
        unsafe { ng_platform_combo_box_get_selected(self.handle.handle()) }
    }

    /// See [`selected`](Self::selected).
    #[deprecated(note = "use `selected`")]
    pub fn get_selected(&self) -> i32 {
        self.selected()
    }

    /// Remove all items from the list.
    pub fn clear(&mut self) -> AureaResult<()> {
        let result = unsafe { ng_platform_combo_box_clear(self.handle.handle()) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Enables or disables user interaction with the combo box.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_combo_box_set_enabled(self.handle.handle(), if enabled { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }
}

impl Element for ComboBox {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {
        unsafe {
            ng_platform_combo_box_invalidate(self.handle.handle());
        }
    }
}
