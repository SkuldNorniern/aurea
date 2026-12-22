use super::native::NativeElement;
use crate::ffi::{
    c_text, ng_platform_element_set_accessible_name, ng_platform_element_set_enabled,
    ng_platform_element_set_min_size, ng_platform_element_set_tooltip,
    ng_platform_element_set_visible, status,
};
use crate::render::{Rect, Size};
use crate::{AureaError, AureaResult};
use std::os::raw::{c_int, c_void};

/// Base trait for all native GUI elements.
///
/// An element is the [`NativeElement`] it answers with. A type made of other elements hands on
/// the one it is built from; everything else here is provided.
///
/// ```rust,no_run
/// use aurea::elements::{Element, Label, NativeElement};
///
/// struct Status {
///     label: Label,
/// }
///
/// impl Element for Status {
///     fn native(&self) -> &NativeElement {
///         self.label.native()
///     }
/// }
/// ```
pub trait Element {
    /// The control this element is.
    fn native(&self) -> &NativeElement;

    /// The native handle, for FFI calls.
    fn handle(&self) -> *mut c_void {
        self.native().handle()
    }

    /// Tells the element that a container has taken it into its native hierarchy and will free it.
    fn released_to_parent(&self) {
        self.native().released_to_parent();
    }

    /// Invalidates the whole element, or only `rect` when given.
    fn invalidate(&self, rect: Option<Rect>) {
        if let Some(r) = rect {
            self.invalidate_rect(r);
        } else {
            self.invalidate_all();
        }
    }

    /// Invalidates the whole element.
    fn invalidate_all(&self) {
        self.native().redraw(None);
    }

    /// Invalidates `rect` of the element.
    fn invalidate_rect(&self, rect: Rect) {
        self.native().redraw(Some(rect));
    }

    /// Asks for a new layout pass. Does nothing by default.
    fn request_layout(&self) {}

    /// Greys the element out and stops its input.
    fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let handle = self.native().live()?;
        let result = unsafe { ng_platform_element_set_enabled(handle, c_int::from(enabled)) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Shows or hides the element; its container closes the gap.
    fn set_visible(&self, visible: bool) -> AureaResult<()> {
        let handle = self.native().live()?;
        let result = unsafe { ng_platform_element_set_visible(handle, c_int::from(visible)) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Sets the smallest size layout gives it, in logical pixels.
    fn set_min_size(&self, size: Size<u16>) -> AureaResult<()> {
        let handle = self.native().live()?;
        let result = unsafe {
            ng_platform_element_set_min_size(
                handle,
                c_int::from(size.width),
                c_int::from(size.height),
            )
        };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// The text shown while the pointer rests on it; empty clears it. Nothing shows on touch hosts,
    /// where no pointer rests.
    fn set_tooltip(&self, text: &str) -> AureaResult<()> {
        let text = c_text(text)?;
        let handle = self.native().live()?;
        status("Element::set_tooltip", unsafe {
            ng_platform_element_set_tooltip(handle, text.as_ptr())
        })
    }

    /// The name screen readers give the element when no label names it, such as an icon button
    /// or an editor; empty clears it.
    fn set_accessible_name(&self, name: &str) -> AureaResult<()> {
        let name = c_text(name)?;
        let handle = self.native().live()?;
        let code = unsafe { ng_platform_element_set_accessible_name(handle, name.as_ptr()) };
        status("Element::set_accessible_name", code)
    }
}

/// An element that holds other elements. It takes each child and frees it with itself.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Axis, Container, Label, Stack};
///
/// let row = Stack::new(Axis::Row)?
///     .child(Label::new("Name")?)?
///     .child_weighted(Label::new("Value")?, 1.0)?;
/// # let _ = row;
/// # Ok(())
/// # }
/// ```
pub trait Container: Element {
    /// Builder form of [`Self::add`].
    fn child<E: Element + 'static>(mut self, element: E) -> AureaResult<Self>
    where
        Self: Sized,
    {
        self.add(element)?;
        Ok(self)
    }

    /// Builder form of [`Self::add_weighted`].
    fn child_weighted<E: Element + 'static>(mut self, element: E, weight: f32) -> AureaResult<Self>
    where
        Self: Sized,
    {
        self.add_weighted(element, weight)?;
        Ok(self)
    }

    /// Adds `element` with no layout weight.
    fn add<E: Element + 'static>(&mut self, element: E) -> AureaResult<()> {
        self.add_weighted(element, 0.0)
    }

    /// Adds `element` with the given layout weight.
    ///
    /// Every child gets its natural size along the stack; the room left over is shared among
    /// the weighted children in proportion to their weights. A weight of 0 never grows. A
    /// canvas keeps no natural size after its first layout, so one that should fill the space
    /// needs a positive weight.
    fn add_weighted<E: Element + 'static>(&mut self, element: E, weight: f32) -> AureaResult<()>;

    /// Adds each element with no layout weight.
    fn add_all<E, I>(&mut self, elements: I) -> AureaResult<()>
    where
        E: Element + 'static,
        I: IntoIterator<Item = E>,
    {
        self.add_all_weighted(elements, 0.0)
    }

    /// Adds each element with the given layout weight.
    fn add_all_weighted<E, I>(&mut self, elements: I, weight: f32) -> AureaResult<()>
    where
        E: Element + 'static,
        I: IntoIterator<Item = E>,
    {
        for element in elements {
            self.add_weighted(element, weight)?;
        }
        Ok(())
    }
}
