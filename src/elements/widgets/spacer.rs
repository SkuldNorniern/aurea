//! Layout spacer for distributing space in containers.

use super::Label;
use crate::AureaResult;
use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use aurea_foundation::opaque_debug;

/// An empty element that takes the free room in a stack, by its weight.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Axis, Button, Container, Spacer, Stack};
///
/// let row = Stack::new(Axis::Row)?
///     .child(Button::new("Cancel")?)?
///     .child_weighted(Spacer::new()?, 1.0)?
///     .child(Button::new("Save")?)?;
/// # let _ = row;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct Spacer {
    inner: Label,
}

impl Spacer {
    /// A spacer. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        let inner = Label::new("")?;
        Ok(Self { inner })
    }
}

impl Element for Spacer {
    fn native(&self) -> &NativeElement {
        self.inner.native()
    }
}

opaque_debug! {
    [] Spacer, "Spacer" { inner }
}
