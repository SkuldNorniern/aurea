//! Layout spacer for distributing space in containers.

use super::Label;
use crate::AureaResult;
use crate::elements::native::NativeElement;
use crate::elements::traits::Element;

/// An empty label that takes the free space in a stack, by its weight.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Container, Orientation, Stack};
/// use aurea::{Button, Spacer};
///
/// let mut row = Stack::new(Orientation::Horizontal)?;
/// row.add(Button::new("Cancel")?)?;
/// row.add_weighted(Spacer::new()?, 1.0)?;
/// row.add(Button::new("Save")?)?;
/// # Ok(())
/// # }
/// ```
pub struct Spacer {
    inner: Label,
}

impl Spacer {
    /// Create a new spacer.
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
