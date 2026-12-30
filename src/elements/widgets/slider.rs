use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::traits::Element;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;
use std::cmp::Ordering;

/// A slider over a range of numbers.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::Slider;
///
/// let mut volume = Slider::new(0.0, 100.0)?
///     .initial_value(40.0)?
///     .on_change(|value| println!("volume {value}"))?;
/// volume.set_value(65.0)?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct Slider {
    handle: NativeElement,
    change: Option<CallbackWatch>,
}

impl Slider {
    /// A slider over `min..max`, starting at `min`. Errors unless both are finite and
    /// `min < max`, off the UI thread, or when the platform makes none.
    pub fn new(min: f64, max: f64) -> AureaResult<Self> {
        if !min.is_finite() || !max.is_finite() || min.partial_cmp(&max) != Some(Ordering::Less) {
            return Err(AureaError::ElementOperationFailed);
        }

        require_ui()?;
        let handle = unsafe { ng_platform_create_slider(min, max) };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        let mut slider = Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_slider_invalidate(h) }),
            change: None,
        };
        slider.set_value(min)?;
        Ok(slider)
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

    /// A slider at `value`; NaN starts at `min`.
    #[deprecated(
        since = "0.2.0",
        note = "use `Slider::new(min, max)?.initial_value(v)`"
    )]
    pub fn with_value(min: f64, max: f64, value: f64) -> AureaResult<Self> {
        let value = if value.is_nan() { min } else { value };
        Self::new(min, max)?.initial_value(value)
    }

    /// Sets the value, clamped to the range. NaN is an error. Does not call the change handler.
    pub fn set_value(&mut self, value: f64) -> AureaResult<()> {
        if value.is_nan() {
            return Err(AureaError::ElementOperationFailed);
        }
        let result = unsafe { ng_platform_slider_set_value(self.handle.live()?, value) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Calls `on_change` with the value while the user drags, in place of the one before.
    /// [`Slider::set_value`] does not call it.
    pub fn set_on_change(&mut self, on_change: impl Fn(f64) + 'static) -> AureaResult<()> {
        let handle = self.handle.live()?;
        self.change = None;
        self.change = Some(self.handle.watch_change(move || {
            on_change(unsafe { ng_platform_slider_get_value(handle) });
        })?);
        Ok(())
    }

    /// The current value.
    pub fn value(&self) -> f64 {
        unsafe { ng_platform_slider_get_value(self.handle.handle()) }
    }

    /// See [`value`](Self::value).
    #[deprecated(since = "0.2.0", note = "use `value`")]
    pub fn get_value(&self) -> f64 {
        self.value()
    }

    /// Greys the slider out and stops its input, or brings it back.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_slider_set_enabled(self.handle.live()?, if enabled { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }
}

impl Element for Slider {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

opaque_debug! {
    [] Slider, "Slider" { handle }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_vendor = "apple"))]
    use crate::Window;
    #[cfg(windows)]
    use std::os::raw::c_void;
    #[cfg(windows)]
    use std::ptr::null_mut;

    #[test]
    fn endless_ranges_are_refused() {
        assert!(Slider::new(0.0, f64::INFINITY).is_err());
        assert!(Slider::new(f64::NEG_INFINITY, 0.0).is_err());
        assert!(Slider::new(f64::NAN, 1.0).is_err());
    }

    // libtest is off the main thread, which Apple needs
    #[cfg(not(target_vendor = "apple"))]
    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn a_nan_value_leaves_the_slider_where_it_was() -> AureaResult<()> {
        let _window = Window::new("slider", (200, 100))?;
        let mut slider = Slider::new(0.0, 10.0)?;
        assert_eq!(slider.value(), 0.0);
        slider.set_value(4.0)?;
        assert!(slider.set_value(f64::NAN).is_err());
        assert!((slider.value() - 4.0).abs() < 0.01);
        slider.set_value(99.0)?;
        assert_eq!(slider.value(), 10.0);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn native_controls_are_v6_without_an_app_manifest() -> AureaResult<()> {
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        }
        const CCM_GETVERSION: u32 = 0x2008;
        let _window = Window::new("v6", (200, 100))?;
        let slider = Slider::new(0.0, 1.0)?;
        let version = unsafe { SendMessageW(slider.handle(), CCM_GETVERSION, 0, 0) };
        assert_eq!(version, 6);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn comctl32_v5_is_never_loaded() -> AureaResult<()> {
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn K32EnumProcessModules(
                process: *mut c_void,
                modules: *mut *mut c_void,
                bytes: u32,
                needed: *mut u32,
            ) -> i32;
            fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
            fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        }
        let text = |buffer: &[u16], len: u32| {
            String::from_utf16_lossy(&buffer[..len as usize]).to_lowercase()
        };
        let _window = Window::new("v5", (200, 100))?;
        let mut slider = Slider::new(0.0, 1.0)?;
        slider.set_on_change(|_| {})?;
        let mut system = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), 260) };
        let v5 = format!(r"{}\comctl32.dll", text(&system, len));
        let mut modules = vec![null_mut(); 1024];
        let mut needed = 0;
        let bytes = u32::try_from(modules.len() * size_of::<*mut c_void>()).unwrap_or(u32::MAX);
        let listed = unsafe {
            K32EnumProcessModules(
                GetCurrentProcess(),
                modules.as_mut_ptr(),
                bytes,
                &mut needed,
            )
        };
        assert_ne!(listed, 0);
        let count = (needed as usize / size_of::<*mut c_void>()).min(modules.len());
        for &module in &modules[..count] {
            let mut name = [0u16; 1024];
            let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), 1024) };
            assert_ne!(text(&name, len), v5, "comctl32 v5 got loaded");
        }
        Ok(())
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::win32::{Rect, rect};
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;
        use std::ptr::null_mut;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_slider_thumb_fits() -> AureaResult<()> {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn SetWindowPos(
                    hwnd: *mut c_void,
                    after: *mut c_void,
                    x: i32,
                    y: i32,
                    w: i32,
                    h: i32,
                    flags: u32,
                ) -> i32;
            }
            const TBM_GETTHUMBRECT: u32 = 0x0419;
            const SWP_NOMOVE_NOZORDER: u32 = 0x0006;
            let mut window = Window::new("slider height", (400, 300))?;
            let mut stack = Stack::new(Axis::Column)?;
            let slider = Slider::new(0.0, 1.0)?;
            let s = slider.handle();
            stack.add(slider)?;
            window.set_content(stack)?;
            let thumb = || {
                let mut t = Rect::default();
                unsafe { SendMessageW(s, TBM_GETTHUMBRECT, 0, (&raw mut t) as isize) };
                t.bottom - t.top
            };
            let (laid_out, r) = (thumb(), rect(s));
            unsafe {
                SetWindowPos(
                    s,
                    null_mut(),
                    0,
                    0,
                    r.right - r.left,
                    400,
                    SWP_NOMOVE_NOZORDER,
                )
            };
            assert_eq!(laid_out, thumb(), "thumb squashed");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_slider_keeps_fractions() -> AureaResult<()> {
            let _window = Window::new("slider", (400, 300))?;
            let mut slider = Slider::new(0.0, 1.0)?.initial_value(0.37)?;
            assert!((slider.value() - 0.37).abs() < 1e-3, "{}", slider.value());
            slider.set_value(2.0)?;
            assert!((slider.value() - 1.0).abs() < 1e-9);
            assert!(Slider::new(f64::NAN, 1.0).is_err());
            Ok(())
        }
    }
}
