use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::{Container, Element};
use crate::elements::{Axis, Stack};
use crate::ffi::{
    c_title, ng_platform_checkbox_get_checked, ng_platform_checkbox_set_checked,
    ng_platform_create_radio,
};
use crate::{AureaError, AureaResult};
use aurea_foundation::opaque_debug;
use std::cell::Cell;
use std::os::raw::c_void;
use std::ptr::null_mut;
use std::rc::Rc;

/// Radio buttons in a column, one picked at a time. Desktop only: iOS and Android have no such
/// control, and creating one is an error there.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::RadioGroup;
///
/// let mut quality = RadioGroup::new(["Low", "Medium", "High"])?
///     .initial_selected(1)?
///     .on_change(|picked| println!("quality {picked}"))?;
/// quality.set_selected(2)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct RadioGroup {
    stack: Stack,
    radios: Vec<*mut c_void>,
    picked: Rc<Cell<Option<usize>>>,
    change: Vec<CallbackWatch>,
}

struct Radio(NativeElement);

impl Element for Radio {
    fn native(&self) -> &NativeElement {
        &self.0
    }
}

impl RadioGroup {
    /// One button per label. The first is picked, since GTK radio buttons always have one picked.
    /// Errors off the UI thread, on a label with a NUL, or on a phone.
    pub fn new<I, S>(labels: I) -> AureaResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut stack = Stack::new(Axis::Column)?;
        let mut radios = Vec::new();
        let mut previous = null_mut();
        for label in labels {
            let label = c_title(label.as_ref())?;
            let handle = unsafe { ng_platform_create_radio(label.as_ptr(), previous) };
            if handle.is_null() {
                return Err(AureaError::ElementOperationFailed);
            }
            stack.add(Radio(NativeElement::new(handle)))?;
            // the stack's `Radio` keeps it alive as long as the group
            radios.push(handle);
            previous = handle;
        }
        let mut group = Self {
            stack,
            radios,
            picked: Rc::new(Cell::new(None)),
            change: Vec::new(),
        };
        if !group.radios.is_empty() {
            group.set_selected(0)?;
        }
        Ok(group)
    }

    /// Builder form of [`Self::set_selected`].
    pub fn initial_selected(mut self, index: usize) -> AureaResult<Self> {
        self.set_selected(index)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_on_change`], which a widget already made takes.
    pub fn on_change(mut self, on_change: impl Fn(usize) + 'static) -> AureaResult<Self> {
        self.set_on_change(on_change)?;
        Ok(self)
    }

    /// Picks button `index`; the change handler does not hear it. Errors when there is no such
    /// button.
    pub fn set_selected(&mut self, index: usize) -> AureaResult<()> {
        if index >= self.radios.len() {
            return Err(AureaError::ElementOperationFailed);
        }
        for (i, radio) in self.radios.iter().enumerate() {
            let on = i32::from(i == index);
            if unsafe { ng_platform_checkbox_set_checked(*radio, on) } != 0 {
                return Err(AureaError::ElementOperationFailed);
            }
        }
        self.picked.set(Some(index));
        Ok(())
    }

    /// Picks button `index`.
    #[deprecated(since = "0.2.0", note = "use `set_selected`")]
    pub fn select(&mut self, index: usize) -> AureaResult<()> {
        self.set_selected(index)
    }

    /// The button picked now; `None` only with no buttons.
    pub fn selected(&self) -> Option<usize> {
        self.radios
            .iter()
            .position(|radio| unsafe { ng_platform_checkbox_get_checked(*radio) } != 0)
    }

    /// Calls `on_change` with the button the user picked, once per pick, in place of the one
    /// before.
    pub fn set_on_change(&mut self, on_change: impl Fn(usize) + 'static) -> AureaResult<()> {
        self.change.clear();
        let on_change = Rc::new(on_change);
        self.picked.set(self.selected());
        for (i, radio) in self.radios.iter().enumerate() {
            let (radio, picked, on_change) =
                (*radio, Rc::clone(&self.picked), Rc::clone(&on_change));
            // Some platforms also send a change for the old button or the same one again. Only a
            // new pick passes on.
            let watch = NativeElement::watch_change_of(radio, move || {
                let on = unsafe { ng_platform_checkbox_get_checked(radio) } != 0;
                if on && picked.get() != Some(i) {
                    picked.set(Some(i));
                    on_change(i);
                }
            })?;
            self.change.push(watch);
        }
        Ok(())
    }
}

impl Element for RadioGroup {
    fn native(&self) -> &NativeElement {
        self.stack.native()
    }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(any(target_vendor = "apple", target_os = "android"))))]
mod tests {
    use super::*;
    use crate::Window;
    use std::cell::RefCell;

    #[test]
    #[ignore = "creates native widgets; run with --ignored"]
    fn one_is_picked_at_a_time() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        let mut group = RadioGroup::new(["Low", "Mid", "High"])?;
        assert_eq!(group.selected(), Some(0));
        group.set_selected(1)?;
        assert_eq!(group.selected(), Some(1));
        group.set_selected(2)?;
        assert_eq!(group.selected(), Some(2));
        assert!(group.set_selected(9).is_err());
        assert_eq!(group.selected(), Some(2));
        Ok(())
    }

    #[test]
    #[ignore = "creates native widgets; run with --ignored"]
    fn select_stays_quiet() -> AureaResult<()> {
        let _window = Window::new("test", (200, 100))?;
        let heard = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&heard);
        let mut group =
            RadioGroup::new(["Low", "Mid"])?.on_change(move |i| sink.borrow_mut().push(i))?;
        group.set_selected(1)?;
        assert!(heard.borrow().is_empty());
        Ok(())
    }
}

opaque_debug! {
    [] RadioGroup, "RadioGroup" { stack, picked }
}
