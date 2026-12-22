use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_title;
use crate::registry::elements::{
    next_button_id, register_button_callback, unregister_button_callback,
};
use crate::render::Rect;
use crate::{AureaError, AureaResult, ffi::*};
use std::{ffi::CString, os::raw::c_void};

/// A push button that runs a callback when clicked.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Container, Orientation, Stack};
/// use aurea::Button;
///
/// let mut row = Stack::new(Orientation::Horizontal)?;
/// row.add(Button::with_callback("Save", || println!("saved"))?)?;
/// # Ok(())
/// # }
/// ```
pub struct Button {
    handle: NativeElement,
    _title: CString,
    _id: u32,
}

impl Button {
    /// Create a button with a title and no callback.
    pub fn new(title: &str) -> AureaResult<Self> {
        Self::with_callback(title, || {})
    }

    /// Create a button with a title that runs a callback when clicked.
    pub fn with_callback<F>(title: &str, callback: F) -> AureaResult<Self>
    where
        F: Fn() + 'static,
    {
        let id = next_button_id();

        let title = c_title(title)?;
        let handle = unsafe { ng_platform_create_button(title.as_ptr(), id) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        register_button_callback(id, callback);

        Ok(Self {
            handle: NativeElement::new(handle),
            _title: title,
            _id: id,
        })
    }
}

impl Button {
    /// Id this button's callback is registered under.
    #[doc(hidden)]
    pub fn callback_id(&self) -> u32 {
        self._id
    }
}

impl Element for Button {
    fn handle(&self) -> *mut c_void {
        self.handle.handle()
    }

    fn released_to_parent(&self) {
        self.handle.released_to_parent();
    }

    unsafe fn invalidate_platform(&self, _rect: Option<Rect>) {
        unsafe {
            ng_platform_button_invalidate(self.handle.handle());
        }
    }
}

impl Drop for Button {
    fn drop(&mut self) {
        unregister_button_callback(self._id);
    }
}

#[cfg(test)]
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
        let button = Button::with_callback("go", move || f.set(f.get() + 1))?;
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

        use crate::elements::{Button, Container, Element, Orientation, Stack};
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
            let button = Button::with_callback("Go", move || counter.set(counter.get() + 1))?;
            let hwnd = button.handle();

            let mut stack = Stack::new(Orientation::Vertical)?;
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
            let button = Button::with_callback("Go", move || flag.set(true))?;
            let hwnd = button.handle();

            let mut inner = Stack::new(Orientation::Horizontal)?;
            inner.add(button)?;
            let mut outer = Stack::new(Orientation::Vertical)?;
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
            let mut stack = Stack::new(Orientation::Vertical)?;
            let mut handles = Vec::new();

            for index in 0..5 {
                let counter = Rc::clone(&hits);
                let button = Button::with_callback(&format!("B{index}"), move || {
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

        use crate::elements::{Button, Container, Element, Orientation, Stack};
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
            let button = Button::with_callback("Go", move || counter.set(counter.get() + 1))?;
            let handle = button.handle();

            let mut stack = Stack::new(Orientation::Vertical)?;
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
            let button = Button::with_callback("Go", move || flag.set(true))?;
            let handle = button.handle();

            let mut inner = Stack::new(Orientation::Horizontal)?;
            inner.add(button)?;
            let mut outer = Stack::new(Orientation::Vertical)?;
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
            let mut stack = Stack::new(Orientation::Vertical)?;
            let mut handles = Vec::new();

            for index in 0..5 {
                let counter = Rc::clone(&hits);
                let button = Button::with_callback(&format!("B{index}"), move || {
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
            let button = Button::with_callback("Go", move || *counted.borrow_mut() += 1)?;
            let b = button.handle();
            let checkbox = Checkbox::new("Check")?;
            let c = checkbox.handle();
            let mut root = Stack::new(Orientation::Vertical)?;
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
