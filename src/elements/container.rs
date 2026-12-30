use super::native::NativeElement;
use super::traits::{Container, Element};
use crate::elements::Axis;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;
use std::any::Any;
use std::os::raw::c_int;

/// A native container that puts its children in a row or a column.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::Window;
/// use aurea::elements::{Axis, Button, Container, Label, Stack};
///
/// let column = Stack::new(Axis::Column)?
///     .padding(12)?
///     .spacing(8)?
///     .child(Label::new("Name")?)?
///     .child(Button::new("Done")?)?;
/// let mut window = Window::new("Form", (320, 200))?;
/// window.set_content(column)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct Stack {
    handle: NativeElement,
    children: Vec<Box<dyn Any>>,
}

impl Stack {
    /// An empty stack along `axis`. Errors off the UI thread or when the platform makes none.
    pub fn new(axis: Axis) -> AureaResult<Self> {
        let is_vertical = c_int::from(axis == Axis::Column);

        require_ui()?;
        let handle = unsafe { ng_platform_create_box(is_vertical) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_box_invalidate(h) }),
            children: Vec::new(),
        })
    }

    /// Builder form of [`Self::set_spacing`].
    pub fn spacing(mut self, spacing: u16) -> AureaResult<Self> {
        self.set_spacing(spacing)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_padding`].
    pub fn padding(mut self, padding: u16) -> AureaResult<Self> {
        self.set_padding(padding)?;
        Ok(self)
    }

    /// Sets the gap between children, in logical pixels.
    pub fn set_spacing(&mut self, spacing: u16) -> AureaResult<()> {
        let result =
            unsafe { ng_platform_box_set_spacing(self.handle.live()?, c_int::from(spacing)) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// Sets the margin inside the edges, in logical pixels.
    pub fn set_padding(&mut self, padding: u16) -> AureaResult<()> {
        let result =
            unsafe { ng_platform_box_set_padding(self.handle.live()?, c_int::from(padding)) };
        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }
}

impl Element for Stack {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

impl Stack {
    /// Adds each element with the same layout weight.
    #[deprecated(since = "0.2.0", note = "use `Container::add_all_weighted`")]
    pub fn add_many<E, I>(&mut self, elements: I, weight: f32) -> AureaResult<()>
    where
        E: Element + 'static,
        I: IntoIterator<Item = E>,
    {
        <Self as Container>::add_all_weighted(self, elements, weight)
    }
}

impl Container for Stack {
    fn add_weighted<E: Element + 'static>(&mut self, element: E, weight: f32) -> AureaResult<()> {
        // one reference, so what is attached is what is released
        let native = element.native();
        let result = unsafe { ng_platform_box_add(self.handle.live()?, native.live()?, weight) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        native.released_to_parent();

        self.children.push(Box::new(element));
        Ok(())
    }
}

opaque_debug! {
    [] Stack, "Stack" { handle }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(test)]
    #[cfg(feature = "widgets")]
    mod ownership {
        use super::{Axis, Stack};
        use crate::{AureaResult, Container, Window};

        #[test]
        #[cfg(feature = "widgets")]
        #[ignore = "creates native widgets; run with --ignored"]
        fn ownership_survives_repetition() -> AureaResult<()> {
            use crate::elements::{Button, Label};

            let mut window = Window::new("stress", (300, 200))?;

            for round in 0..200 {
                drop(Label::new("loose")?);

                let mut stack = Stack::new(Axis::Column)?;
                stack.add(Button::new("adopted")?)?;
                stack.add(Label::new("also adopted")?)?;
                drop(stack);

                let mut outer = Stack::new(Axis::Column)?;
                let mut inner = Stack::new(Axis::Row)?;
                inner.add(Label::new("deep")?)?;
                outer.add(inner)?;
                drop(outer);

                let mut content = Stack::new(Axis::Column)?;
                content.add(Label::new(&format!("round {round}"))?)?;
                window.set_content(content)?;
            }

            window.set_title("done")?;
            Ok(())
        }

        #[test]
        #[ignore = "creates native widgets; run with --ignored"]
        fn a_container_asks_for_the_control_once() -> AureaResult<()> {
            use crate::elements::{Element, Label, NativeElement};
            use std::cell::Cell;
            use std::rc::Rc;

            /// Answers with another control every time after the first.
            struct Flips {
                first: Label,
                then: Label,
                asked: Rc<Cell<u32>>,
            }

            impl Element for Flips {
                fn native(&self) -> &NativeElement {
                    let asked = self.asked.replace(self.asked.get() + 1);
                    if asked == 0 {
                        self.first.native()
                    } else {
                        self.then.native()
                    }
                }
            }

            let _window = Window::new("once", (200, 100))?;
            let asked = Rc::new(Cell::new(0));
            let flips = Flips {
                first: Label::new("first")?,
                then: Label::new("then")?,
                asked: Rc::clone(&asked),
            };
            let (first, then) = (flips.first.native().share(), flips.then.native().share());
            let mut stack = Stack::new(Axis::Column)?;
            stack.add(flips)?;
            assert_eq!(asked.get(), 1);
            assert!(!first.owns(), "the attached control is the parent's now");
            assert!(then.owns(), "the other one still frees itself");
            Ok(())
        }

        #[test]
        #[ignore = "creates native widgets; run with --ignored"]
        fn a_control_shared_past_its_window_is_still_safe_to_use() -> AureaResult<()> {
            use crate::AureaError;
            use crate::elements::{Element, Label, NativeElement, Shared};
            use std::rc::Rc;

            struct Again(Rc<Label>);

            impl Element for Again {
                fn native(&self) -> &NativeElement {
                    self.0.native()
                }
            }

            let label = Rc::new(Label::new("kept")?);
            let shared = Shared::new(Label::new("shared")?);
            let mut window = Window::new("gone", (200, 100))?;
            let mut stack = Stack::new(Axis::Column)?;
            stack.add(Again(Rc::clone(&label)))?;
            stack.add(shared.clone())?;
            window.set_content(stack)?;
            drop(window);

            assert!(!shared.is_alive());
            let _later = Window::new("later", (200, 100))?;
            let mut other = Stack::new(Axis::Column)?;
            assert!(matches!(
                other.add(shared.clone()),
                Err(AureaError::ElementDestroyed)
            ));
            assert!(matches!(
                shared.set_enabled(false),
                Err(AureaError::ElementDestroyed)
            ));
            // whatever these answer, they reach a handle still held
            let _ = label.set_enabled(false);
            let _ = other.add(Again(label));
            Ok(())
        }
    }

    #[cfg(all(target_os = "linux", feature = "widgets"))]
    mod drawing {
        use super::{Axis, Stack};
        use crate::render::{Canvas, RendererBackend};
        use crate::{AureaResult, Container, Window};
        use std::ffi::{CStr, c_char, c_int, c_void};
        use std::ptr::null_mut;
        use std::slice::from_raw_parts;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        static WARNINGS: AtomicU32 = AtomicU32::new(0);

        #[repr(C)]
        struct LogField {
            key: *const c_char,
            value: *const c_void,
            length: isize,
        }

        type Writer = extern "C" fn(c_int, *const LogField, usize, *mut c_void) -> c_int;

        unsafe extern "C" {
            fn g_log_set_writer_func(writer: Writer, data: *mut c_void, free: *const c_void);
        }

        /// Counts the messages naming the stack; GTK logs through GLib's structured writer.
        extern "C" fn count(
            _level: c_int,
            fields: *const LogField,
            len: usize,
            _data: *mut c_void,
        ) -> c_int {
            for field in unsafe { from_raw_parts(fields, len) } {
                if unsafe { CStr::from_ptr(field.key) } == c"MESSAGE" {
                    let text = unsafe { CStr::from_ptr(field.value.cast()) }.to_string_lossy();
                    if text.contains("AureaStack") {
                        WARNINGS.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            1
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn gtk_draws_a_stack_without_a_warning() -> AureaResult<()> {
            // GLib takes a writer once per process
            unsafe { g_log_set_writer_func(count, null_mut(), null_mut()) };
            let mut window = Window::new("stack", (300, 200))?;
            let mut stack = Stack::new(Axis::Column)?;
            stack.add_weighted(Canvas::new((100, 100), RendererBackend::Cpu)?, 1.0)?;
            window.set_content(stack)?;
            window.show();
            let end = Instant::now() + Duration::from_millis(500);
            while Instant::now() < end {
                window.poll_events();
                sleep(Duration::from_millis(10));
            }
            assert_eq!(WARNINGS.load(Ordering::Relaxed), 0);
            Ok(())
        }
    }
}
