use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::os::raw::c_void;

/// A checkbox with a text label and a checked state.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::Checkbox;
///
/// let mut notify = Checkbox::with_checked("Notify me", true)?;
/// notify.on_change(|checked| println!("notify: {checked}"))?;
/// notify.set_checked(false)?;
/// # Ok(())
/// # }
/// ```
pub struct Checkbox {
    handle: NativeElement,
    change: Option<CallbackWatch>,
}

impl Checkbox {
    /// Create an unchecked checkbox with a label.
    pub fn new(label: &str) -> AureaResult<Self> {
        Self::with_checked(label, false)
    }

    /// Create a checkbox with initial checked state.
    pub fn with_checked(label: &str, checked: bool) -> AureaResult<Self> {
        let label = c_title(label)?;
        let handle = unsafe { ng_platform_create_checkbox(label.as_ptr()) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        let mut checkbox = Self {
            handle: NativeElement::new(handle),
            change: None,
        };
        checkbox.set_checked(checked)?;
        Ok(checkbox)
    }

    /// Calls `on_change` with the new state when the user toggles it; [`Checkbox::set_checked`]
    /// does not.
    pub fn on_change(&mut self, on_change: impl Fn(bool) + 'static) -> AureaResult<()> {
        let handle = self.handle.handle();
        self.change = None;
        self.change = Some(self.handle.watch_change(move || {
            on_change(unsafe { ng_platform_checkbox_get_checked(handle) } != 0);
        })?);
        Ok(())
    }

    /// Set the checked state.
    pub fn set_checked(&mut self, checked: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_checkbox_set_checked(self.handle.handle(), if checked { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Whether the checkbox is checked.
    pub fn is_checked(&self) -> bool {
        unsafe { ng_platform_checkbox_get_checked(self.handle.handle()) != 0 }
    }

    /// See [`is_checked`](Self::is_checked).
    #[deprecated(note = "use `is_checked`")]
    pub fn get_checked(&self) -> bool {
        self.is_checked()
    }

    /// Enables or disables user interaction with the checkbox.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_checkbox_set_enabled(self.handle.handle(), if enabled { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Toggle the checked state and return the new value.
    pub fn toggle(&mut self) -> AureaResult<bool> {
        let next = !self.is_checked();
        self.set_checked(next)?;
        Ok(next)
    }
}

impl Element for Checkbox {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {
        unsafe {
            ng_platform_checkbox_invalidate(self.handle.handle());
        }
    }
}
