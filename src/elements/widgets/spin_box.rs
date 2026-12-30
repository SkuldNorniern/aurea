use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::Element;
use crate::ffi::{
    ng_platform_create_spin_box, ng_platform_spin_box_get_value, ng_platform_spin_box_set_value,
    status,
};
use crate::window::require_ui;
use crate::{AureaError, AureaResult};
use aurea_foundation::opaque_debug;

/// A number the user types or steps with arrows. On iOS it is a stepper with no text, so show the
/// value beside it; Android has none, and creating one is an error there.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::SpinBox;
///
/// let mut size = SpinBox::new(0.0, 100.0, 2.5)?
///     .initial_value(42.5)?
///     .on_change(|value| println!("size {value}"))?;
/// size.set_value(50.0)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct SpinBox {
    handle: NativeElement,
    change: Option<CallbackWatch>,
}

impl SpinBox {
    /// Over `min..=max`, moved `step` at a press, starting at `min`. Errors off the UI thread,
    /// on Android, or when the platform refuses the range.
    pub fn new(min: f64, max: f64, step: f64) -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_spin_box(min, max, step, min) };
        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(Self {
            handle: NativeElement::new(handle),
            change: None,
        })
    }

    /// Builder form of [`Self::set_value`].
    pub fn initial_value(mut self, value: f64) -> AureaResult<Self> {
        self.set_value(value)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_change`], which a widget already made takes.
    pub fn on_change(mut self, on_change: impl Fn(f64) + 'static) -> AureaResult<Self> {
        self.set_on_change(on_change)?;
        Ok(self)
    }

    /// The value now, kept in range. What is being typed counts once it reads as a number.
    pub fn value(&self) -> f64 {
        unsafe { ng_platform_spin_box_get_value(self.handle.handle()) }
    }

    /// Sets the value, kept in range; the change handler does not hear it.
    pub fn set_value(&mut self, value: f64) -> AureaResult<()> {
        status("SpinBox::set_value", unsafe {
            ng_platform_spin_box_set_value(self.handle.live()?, value)
        })
    }

    /// Calls `on_change` with the value when the user changes it, in place of the one before.
    pub fn set_on_change(&mut self, on_change: impl Fn(f64) + 'static) -> AureaResult<()> {
        let handle = self.handle.live()?;
        self.change = None;
        self.change = Some(self.handle.watch_change(move || {
            on_change(unsafe { ng_platform_spin_box_get_value(handle) });
        })?);
        Ok(())
    }
}

impl Element for SpinBox {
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
    fn the_value_stays_in_range() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        let mut spin = SpinBox::new(0.0, 10.0, 0.5)?;
        assert_eq!(spin.value(), 0.0);
        spin.set_value(2.5)?;
        assert_eq!(spin.value(), 2.5);
        spin.set_value(99.0)?;
        assert_eq!(spin.value(), 10.0);
        spin.set_value(-5.0)?;
        assert_eq!(spin.value(), 0.0);
        Ok(())
    }

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn set_value_stays_quiet() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        use std::cell::Cell;
        use std::rc::Rc;

        let heard = Rc::new(Cell::new(0));
        let sink = Rc::clone(&heard);
        let mut spin =
            SpinBox::new(0.0, 10.0, 1.0)?.on_change(move |_| sink.set(sink.get() + 1))?;
        spin.set_value(4.0)?;
        assert_eq!(heard.get(), 0);
        Ok(())
    }
}

opaque_debug! {
    [] SpinBox, "SpinBox" { handle }
}
