use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;

/// A checkbox with a label.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::Checkbox;
///
/// let mut notify = Checkbox::new("Notify me")?
///     .checked(true)?
///     .on_change(|checked| println!("notify: {checked}"))?;
/// notify.set_checked(false)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct Checkbox {
    handle: NativeElement,
    change: Option<CallbackWatch>,
}

impl Checkbox {
    /// An unchecked box reading `label`. Errors off the UI thread, on a label with a NUL, or when
    /// the platform makes none.
    pub fn new(label: &str) -> AureaResult<Self> {
        require_ui()?;
        let label = c_title(label)?;
        let handle = unsafe { ng_platform_create_checkbox(label.as_ptr()) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_checkbox_invalidate(h) }),
            change: None,
        })
    }

    /// Builder form of [`Self::set_checked`].
    pub fn checked(mut self, checked: bool) -> AureaResult<Self> {
        self.set_checked(checked)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_change`], which a widget already made takes.
    pub fn on_change(mut self, on_change: impl Fn(bool) + 'static) -> AureaResult<Self> {
        self.set_on_change(on_change)?;
        Ok(self)
    }

    /// A box that starts as `checked`.
    #[deprecated(since = "0.2.0", note = "use `Checkbox::new(label)?.checked(b)`")]
    pub fn with_checked(label: &str, checked: bool) -> AureaResult<Self> {
        Self::new(label)?.checked(checked)
    }

    /// Calls `on_change` with the new state when the user toggles the box, in place of the one
    /// before. [`Checkbox::set_checked`] does not call it.
    pub fn set_on_change(&mut self, on_change: impl Fn(bool) + 'static) -> AureaResult<()> {
        let handle = self.handle.live()?;
        self.change = None;
        self.change = Some(self.handle.watch_change(move || {
            on_change(unsafe { ng_platform_checkbox_get_checked(handle) } != 0);
        })?);
        Ok(())
    }

    /// Checks or unchecks the box.
    pub fn set_checked(&mut self, checked: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_checkbox_set_checked(self.handle.live()?, if checked { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Whether the box is checked.
    pub fn is_checked(&self) -> bool {
        unsafe { ng_platform_checkbox_get_checked(self.handle.handle()) != 0 }
    }

    /// See [`is_checked`](Self::is_checked).
    #[deprecated(since = "0.2.0", note = "use `is_checked`")]
    pub fn get_checked(&self) -> bool {
        self.is_checked()
    }

    /// Greys the box out and stops its input, or brings it back.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_checkbox_set_enabled(self.handle.live()?, if enabled { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Flips the box and returns the new state.
    pub fn toggle(&mut self) -> AureaResult<bool> {
        let next = !self.is_checked();
        self.set_checked(next)?;
        Ok(next)
    }
}

impl Element for Checkbox {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

opaque_debug! {
    [] Checkbox, "Checkbox" { handle }
}
