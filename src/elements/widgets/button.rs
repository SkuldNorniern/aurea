use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::registry::elements::{
    next_button_id, register_button_callback, unregister_button_callback,
};
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;

/// A push button.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Axis, Button, Container, Stack};
///
/// let save = Button::new("Save")?.on_click(|| println!("saved"))?;
/// let row = Stack::new(Axis::Row)?.child(save)?;
/// # let _ = row;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct Button {
    handle: NativeElement,
    id: u32,
}

impl Button {
    /// A button reading `title`. Errors off the UI thread, on a title with a NUL, or when the
    /// platform makes none.
    pub fn new(title: &str) -> AureaResult<Self> {
        require_ui()?;
        let id = next_button_id();

        let title = c_title(title)?;
        let handle = unsafe { ng_platform_create_button(title.as_ptr(), id) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_button_invalidate(h) }),
            id,
        })
    }

    /// Builder form of [`Self::set_on_click`], which a widget already made takes.
    pub fn on_click(mut self, on_click: impl Fn() + 'static) -> AureaResult<Self> {
        self.set_on_click(on_click)?;
        Ok(self)
    }

    /// Calls `on_click` on each click, in place of the one before.
    pub fn set_on_click(&mut self, on_click: impl Fn() + 'static) -> AureaResult<()> {
        register_button_callback(self.id, on_click);
        Ok(())
    }

    /// A button with a click handler.
    #[deprecated(since = "0.2.0", note = "use `Button::new(title)?.on_click(f)`")]
    pub fn with_callback<F>(title: &str, callback: F) -> AureaResult<Self>
    where
        F: Fn() + 'static,
    {
        Self::new(title)?.on_click(callback)
    }
}

impl Button {
    /// Id this button's callback is registered under.
    #[doc(hidden)]
    pub fn callback_id(&self) -> u32 {
        self.id
    }
}

impl Element for Button {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

impl Drop for Button {
    fn drop(&mut self) {
        unregister_button_callback(self.id);
    }
}

opaque_debug! {
    [] Button, "Button" { handle }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {

    use crate::registry::elements::invoke_button_callback;
    use crate::{AureaResult, Window};

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn dropping_a_button_drops_its_callback() -> AureaResult<()> {
        use crate::elements::Button;
        use std::cell::Cell;
        use std::rc::Rc;

        let _window = Window::new("callback lifetime", (200, 100))?;

        let fired = Rc::new(Cell::new(0));
        let f = Rc::clone(&fired);
        let button = Button::new("go")?.on_click(move || f.set(f.get() + 1))?;
        let id = button.callback_id();

        invoke_button_callback(id);
        assert_eq!(fired.get(), 1, "callback should run while the button lives");

        drop(button);
        invoke_button_callback(id);

        assert_eq!(fired.get(), 1, "callback should be gone with the button");
        assert_eq!(
            Rc::strong_count(&fired),
            1,
            "the registry still holds what the callback captured"
        );
        Ok(())
    }

    #[cfg(all(test, windows))]
    mod click {
        //! A real click has to reach the callback.

        use crate::elements::{Axis, Button, Container, Element, Stack};
        use crate::{AureaResult, Window};
        use std::cell::Cell;
        use std::os::raw::c_void;
        use std::rc::Rc;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageA(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const BM_CLICK: u32 = 0x00F5;

        fn click(hwnd: *mut c_void) {
            unsafe { SendMessageA(hwnd, BM_CLICK, 0, 0) };
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn clicking_a_button_runs_its_callback() -> AureaResult<()> {
            let mut window = Window::new("click", (400, 200))?;

            let fired = Rc::new(Cell::new(0));
            let counter = Rc::clone(&fired);
            let button = Button::new("Go")?.on_click(move || counter.set(counter.get() + 1))?;
            let hwnd = button.handle();

            let mut stack = Stack::new(Axis::Column)?;
            stack.add(button)?;
            window.set_content(stack)?;
            window.show();

            click(hwnd);

            assert_eq!(fired.get(), 1, "the click never reached the callback");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_click_survives_nested_containers() -> AureaResult<()> {
            let mut window = Window::new("nested click", (400, 200))?;

            let fired = Rc::new(Cell::new(false));
            let flag = Rc::clone(&fired);
            let button = Button::new("Go")?.on_click(move || flag.set(true))?;
            let hwnd = button.handle();

            let mut inner = Stack::new(Axis::Row)?;
            inner.add(button)?;
            let mut outer = Stack::new(Axis::Column)?;
            outer.add(inner)?;
            window.set_content(outer)?;
            window.show();

            click(hwnd);

            assert!(fired.get(), "the click was lost between the containers");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn each_button_runs_its_own_callback() -> AureaResult<()> {
            let mut window = Window::new("many buttons", (400, 200))?;

            let hits = Rc::new(Cell::new(0usize));
            let mut stack = Stack::new(Axis::Column)?;
            let mut handles = Vec::new();

            for index in 0..5 {
                let counter = Rc::clone(&hits);
                let button = Button::new(&format!("B{index}"))?.on_click(move || {
                    counter.set(counter.get() | (1 << index));
                })?;
                handles.push(button.handle());
                stack.add(button)?;
            }
            window.set_content(stack)?;
            window.show();

            for hwnd in &handles {
                click(*hwnd);
            }

            assert_eq!(hits.get(), 0b1_1111, "got {:#b}", hits.get());
            Ok(())
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    mod gtk {
        //! A real click has to reach the callback, on GTK.

        use crate::elements::{Axis, Button, Container, Element, Stack};
        use crate::{AureaResult, Window};
        use std::cell::Cell;
        use std::os::raw::c_void;
        use std::rc::Rc;

        unsafe extern "C" {
            fn gtk_button_clicked(button: *mut c_void);
        }

        fn click(handle: *mut c_void) {
            unsafe { gtk_button_clicked(handle) };
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn clicking_a_button_runs_its_callback() -> AureaResult<()> {
            let mut window = Window::new("click", (400, 200))?;

            let fired = Rc::new(Cell::new(0));
            let counter = Rc::clone(&fired);
            let button = Button::new("Go")?.on_click(move || counter.set(counter.get() + 1))?;
            let handle = button.handle();

            let mut stack = Stack::new(Axis::Column)?;
            stack.add(button)?;
            window.set_content(stack)?;
            window.show();

            click(handle);

            assert_eq!(fired.get(), 1, "the click never reached the callback");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_click_survives_nested_containers() -> AureaResult<()> {
            let mut window = Window::new("nested click", (400, 200))?;

            let fired = Rc::new(Cell::new(false));
            let flag = Rc::clone(&fired);
            let button = Button::new("Go")?.on_click(move || flag.set(true))?;
            let handle = button.handle();

            let mut inner = Stack::new(Axis::Row)?;
            inner.add(button)?;
            let mut outer = Stack::new(Axis::Column)?;
            outer.add(inner)?;
            window.set_content(outer)?;
            window.show();

            click(handle);

            assert!(fired.get(), "the click was lost between the containers");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn each_button_runs_its_own_callback() -> AureaResult<()> {
            let mut window = Window::new("many buttons", (400, 200))?;

            let hits = Rc::new(Cell::new(0usize));
            let mut stack = Stack::new(Axis::Column)?;
            let mut handles = Vec::new();

            for index in 0..5 {
                let counter = Rc::clone(&hits);
                let button = Button::new(&format!("B{index}"))?.on_click(move || {
                    counter.set(counter.get() | (1 << index));
                })?;
                handles.push(button.handle());
                stack.add(button)?;
            }
            window.set_content(stack)?;
            window.show();

            for handle in &handles {
                click(*handle);
            }

            assert_eq!(hits.get(), 0b1_1111, "got {:#b}", hits.get());
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::cell::RefCell;
        use std::os::raw::c_void;
        use std::rc::Rc;
        use std::thread::sleep;
        use std::time::Duration;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
            fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const BM_GETCHECK: u32 = 0x00F0;
        const WM_KEYDOWN: u32 = 0x0100;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn enter_clicks_the_focused_button() -> AureaResult<()> {
            const VK_RETURN: usize = 0x0D;
            let mut window = Window::new("enter", (300, 200))?;
            let clicks = Rc::new(RefCell::new(0));
            let counted = clicks.clone();
            let button = Button::new("Go")?.on_click(move || *counted.borrow_mut() += 1)?;
            let b = button.handle();
            let checkbox = Checkbox::new("Check")?;
            let c = checkbox.handle();
            let mut root = Stack::new(Axis::Column)?;
            root.add(button)?;
            root.add(checkbox)?;
            window.set_content(root)?;
            window.show();
            unsafe { SetFocus(b) };
            unsafe { PostMessageW(b, WM_KEYDOWN, VK_RETURN, 0) };
            // A poll stops at its time budget, so one may not reach the key yet.
            for _ in 0..200 {
                window.poll_events();
                if *clicks.borrow() > 0 {
                    break;
                }
                sleep(Duration::from_millis(5));
            }
            assert_eq!(*clicks.borrow(), 1);
            unsafe { SetFocus(c) };
            unsafe { PostMessageW(c, WM_KEYDOWN, VK_RETURN, 0) };
            for _ in 0..20 {
                window.poll_events();
                sleep(Duration::from_millis(5));
            }
            assert!(!checkbox_checked(c));
            Ok(())
        }

        fn checkbox_checked(hwnd: *mut c_void) -> bool {
            unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) == 1 }
        }
    }
}
