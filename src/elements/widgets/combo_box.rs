use super::{c_index, picked};
use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::Element;
use crate::ffi::c_text;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;

/// A drop-down list of text items, one of them selected.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::ComboBox;
///
/// let mut sizes = ComboBox::new()?
///     .items(["Small", "Medium", "Large"])?
///     .initial_selected(1)?
///     .on_change(|index| println!("picked {index}"))?;
/// sizes.add_item("Huge")?;
/// assert_eq!(sizes.selected(), Some(1));
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct ComboBox {
    handle: NativeElement,
    change: Option<CallbackWatch>,
}

impl ComboBox {
    /// An empty combo box. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_combo_box() };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_combo_box_invalidate(h) }),
            change: None,
        })
    }

    /// Builder form of [`Self::add_items`].
    pub fn items<I, S>(mut self, items: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.add_items(items)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_selected`]. Add the items first.
    pub fn initial_selected(mut self, index: usize) -> AureaResult<Self> {
        self.set_selected(Some(index))?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_change`], which a widget already made takes.
    pub fn on_change(mut self, on_change: impl Fn(usize) + 'static) -> AureaResult<Self> {
        self.set_on_change(on_change)?;
        Ok(self)
    }

    /// Calls `on_change` with the new index when the user picks an item, in place of the one
    /// before. [`ComboBox::set_selected`] does not call it.
    pub fn set_on_change(&mut self, on_change: impl Fn(usize) + 'static) -> AureaResult<()> {
        let handle = self.handle.live()?;
        self.change = None;
        self.change = Some(self.handle.watch_change(move || {
            if let Some(index) = picked(unsafe { ng_platform_combo_box_get_selected(handle) }) {
                on_change(index);
            }
        })?);
        Ok(())
    }

    /// A combo box holding `items`.
    #[deprecated(since = "0.2.0", note = "use `ComboBox::new()?.items(..)`")]
    pub fn with_items<I, S>(items: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new()?.items(items)
    }

    /// A combo box holding `items` with one selected.
    #[deprecated(
        since = "0.2.0",
        note = "use `ComboBox::new()?.items(..)?.initial_selected(i)`"
    )]
    pub fn with_items_selected<I, S>(items: I, selected: i32) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let index = picked(selected).ok_or(AureaError::ElementOperationFailed)?;
        Self::new()?.items(items)?.initial_selected(index)
    }

    /// Appends one item. Errors on text with a NUL.
    pub fn add_item(&mut self, item: &str) -> AureaResult<()> {
        let item = c_text(item)?;
        let result = unsafe { ng_platform_combo_box_add_item(self.handle.live()?, item.as_ptr()) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Appends items in order, stopping at the first that fails.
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

    /// Selects the item at `index`, or with `None` no item. Errors when there is no such item, and
    /// on iOS for `None`: its picker always shows a row.
    pub fn set_selected(&mut self, index: Option<usize>) -> AureaResult<()> {
        let index = index.map_or(Ok(-1), c_index)?;
        let result = unsafe { ng_platform_combo_box_set_selected(self.handle.live()?, index) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// The selected index, or `None` when nothing is selected.
    pub fn selected(&self) -> Option<usize> {
        picked(unsafe { ng_platform_combo_box_get_selected(self.handle.handle()) })
    }

    /// See [`selected`](Self::selected). `-1` is nothing.
    #[deprecated(since = "0.2.0", note = "use `selected`")]
    pub fn get_selected(&self) -> i32 {
        unsafe { ng_platform_combo_box_get_selected(self.handle.handle()) }
    }

    /// Removes every item. [`Self::set_selected`] with `None` keeps them.
    pub fn clear(&mut self) -> AureaResult<()> {
        let result = unsafe { ng_platform_combo_box_clear(self.handle.live()?) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Greys the box out and stops its input, or brings it back.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_combo_box_set_enabled(self.handle.live()?, if enabled { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }
}

impl Element for ComboBox {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(any(target_vendor = "apple", target_os = "android"))))]
mod tests {
    use super::*;
    use crate::Window;

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn an_index_past_the_items_is_an_error() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        let mut combo = ComboBox::new()?.items(["a", "b"])?;
        combo.set_selected(Some(1))?;
        assert!(combo.set_selected(Some(2)).is_err());
        assert!(combo.set_selected(Some(usize::MAX)).is_err());
        assert_eq!(combo.selected(), Some(1));
        combo.set_selected(None)?;
        assert_eq!(combo.selected(), None);
        combo.clear()?;
        assert_eq!(combo.selected(), None);
        Ok(())
    }
}

opaque_debug! {
    [] ComboBox, "ComboBox" { handle }
}
