use super::c_index;
use crate::elements::Axis;
use crate::elements::native::NativeElement;
use crate::elements::traits::{Container, Element};
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;
use std::any::Any;
use std::boxed::Box as StdBox;
use std::os::raw::c_int;

/// Two panes with a divider the user drags.
///
/// [`Axis::Row`] puts the panes side by side, [`Axis::Column`] one above the other. It holds two
/// children; a third is an error, and layout weights do nothing.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Axis, Container, Label, SplitView};
///
/// let split = SplitView::new(Axis::Row)?
///     .child(Label::new("Files")?)?
///     .child(Label::new("Editor")?)?;
/// split.set_divider_position(0, 240.0)?; // pixels from the left
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct SplitView {
    handle: NativeElement,
    children: Vec<StdBox<dyn Any>>,
}

impl SplitView {
    /// An empty split view. Errors off the UI thread or when the platform makes none.
    pub fn new(axis: Axis) -> AureaResult<Self> {
        let is_vertical = c_int::from(axis == Axis::Column);

        require_ui()?;
        let handle = unsafe { ng_platform_create_split_view(is_vertical) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle),
            children: Vec::new(),
        })
    }

    /// Moves divider `index` to `position` logical pixels from the leading edge. There is one
    /// divider, 0. Errors on another index or a position that is negative, not finite or 1e7 and
    /// up.
    pub fn set_divider_position(&self, index: usize, position: f32) -> AureaResult<()> {
        if index != 0 || !(0.0..1e7).contains(&position) {
            return Err(AureaError::ElementOperationFailed);
        }
        let result = unsafe {
            ng_platform_split_view_set_divider_position(
                self.handle.live()?,
                c_index(index)?,
                position,
            )
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// A split view with both panes.
    #[deprecated(
        since = "0.2.0",
        note = "use `SplitView::new(axis)?.child(a)?.child(b)`"
    )]
    pub fn with_children<L: Element + 'static, R: Element + 'static>(
        axis: Axis,
        left: L,
        right: R,
    ) -> AureaResult<Self> {
        Self::new(axis)?.child(left)?.child(right)
    }
}

impl Element for SplitView {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

impl Container for SplitView {
    fn add_weighted<E: Element + 'static>(&mut self, element: E, _weight: f32) -> AureaResult<()> {
        let native = element.native();
        let result = unsafe { ng_platform_split_view_add(self.handle.live()?, native.live()?) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        native.released_to_parent();

        self.children.push(StdBox::new(element));
        Ok(())
    }
}

opaque_debug! {
    [] SplitView, "SplitView" { handle }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {

    use crate::{AureaResult, Container, Window};

    #[test]
    #[ignore = "creates native elements; run with --ignored"]
    fn a_split_view_takes_ownership_of_what_it_is_given() -> AureaResult<()> {
        use crate::elements::{Axis, Label, SplitView};

        let _window = Window::new("split ownership", (300, 200))?;

        let mut split = SplitView::new(Axis::Row)?;
        split.add(Label::new("left")?)?;
        split.add(Label::new("right")?)?;
        assert!(
            split.add(Label::new("third")?).is_err(),
            "two panes, as on every platform"
        );
        split.set_divider_position(0, 120.0)?;
        assert!(split.set_divider_position(1, 120.0).is_err());
        assert!(split.set_divider_position(0, -1.0).is_err());
        assert!(split.set_divider_position(0, f32::NAN).is_err());
        assert!(split.set_divider_position(0, f32::INFINITY).is_err());
        drop(split);
        Ok(())
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use crate::elements::widgets::tests::win32::rect;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_split_divider_drags() -> AureaResult<()> {
            const WM_MOUSEMOVE: u32 = 0x0200;
            const WM_LBUTTONDOWN: u32 = 0x0201;
            const WM_LBUTTONUP: u32 = 0x0202;
            let mut window = Window::new("drag", (800, 400))?;
            let left = Label::new("left")?;
            let l = left.handle();
            let split = Shared::new(
                SplitView::new(Axis::Row)?
                    .child(left)?
                    .child(Label::new("right")?)?,
            );
            window.set_content(split.clone())?;
            split.borrow().set_divider_position(0, 300.0)?;
            let width = |h| rect(h).right - rect(h).left;
            let start = width(l);
            let at = |x: i32| ((10 << 16) | (x & 0xFFFF)) as isize;
            let s = split.handle();
            unsafe {
                SendMessageW(s, WM_LBUTTONDOWN, 1, at(start + 2));
                SendMessageW(s, WM_MOUSEMOVE, 1, at(start + 202));
                SendMessageW(s, WM_LBUTTONUP, 0, at(start + 202));
            }
            assert_eq!(width(l), start + 200);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn split_panes_lay_out_their_stacks() -> AureaResult<()> {
            let mut window = Window::new("split", (800, 400))?;
            let view = TextView::new()?;
            let inner = view.handle();
            let mut pane = Stack::new(Axis::Column)?;
            pane.add(Label::new("left")?)?;
            pane.add_weighted(view, 1.0)?;
            let split = Shared::new(
                SplitView::new(Axis::Row)?
                    .child(pane)?
                    .child(Label::new("right")?)?,
            );
            window.set_content(split.clone())?;
            split.borrow().set_divider_position(0, 300.0)?;
            let narrow = rect(inner).right - rect(inner).left;
            split.borrow().set_divider_position(0, 600.0)?;
            let wide = rect(inner).right - rect(inner).left;
            assert!(
                wide - narrow >= 250,
                "pane stack kept {narrow} px, then {wide} px"
            );
            Ok(())
        }
    }
}
