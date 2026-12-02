//! Layout spacer for distributing space in containers.

use super::Label;
use crate::AureaResult;
use crate::elements::traits::Element;
use crate::render::Rect;
use std::os::raw::c_void;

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
    fn handle(&self) -> *mut c_void {
        self.inner.handle()
    }

    fn released_to_parent(&self) {
        self.inner.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, rect: Option<Rect>) {
        use crate::elements::traits::Element;
        unsafe {
            <Label as Element>::invalidate_platform(&self.inner, rect);
        }
    }
}

#[cfg(test)]
mod spacer_tests {
    use crate::{AureaResult, Window};

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn spacers_can_be_created() -> AureaResult<()> {
        use crate::elements::Spacer;

        let _window = Window::new("spacers", 200, 100)?;

        assert!(Spacer::new().is_ok());
        Ok(())
    }
}
