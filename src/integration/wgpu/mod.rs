//! WebGPU/wgpu integration for external renderers.

mod surface_error;

pub use surface_error::{
    SurfaceErrorAction, handle_surface_result_for_canvas, handle_surface_result_for_window,
    notify_surface_recreated_for_canvas, notify_surface_recreated_for_window,
};

#[cfg(all(feature = "wgpu", target_os = "linux"))]
use crate::ffi::ng_platform_window_await_configure;
#[cfg(all(feature = "wgpu", target_os = "macos"))]
use crate::ffi::ng_platform_window_get_content_view;
#[cfg(all(feature = "wgpu", target_os = "linux"))]
use crate::platform::handles::linux_window_handle_from_ptr;
#[cfg(feature = "wgpu")]
use crate::platform::handles::{NativeWindowHandle, raw_handles};
#[cfg(feature = "wgpu")]
use crate::window::Window;
#[cfg(feature = "wgpu")]
use crate::{AureaError, AureaResult};
#[cfg(feature = "wgpu")]
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
#[cfg(feature = "wgpu")]
use wgpu::{Instance, Surface, SurfaceTarget};

/// A window's or canvas's own handle as wgpu takes it. Private: a [`NativeWindowHandle`] on its
/// own says nothing about whether its window still lives.
#[cfg(feature = "wgpu")]
pub(crate) struct Target<'a>(pub(crate) &'a NativeWindowHandle);

#[cfg(feature = "wgpu")]
impl HasWindowHandle for Target<'_> {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let (window, _display) = raw_handles(self.0)?;
        // SAFETY: the borrow of the window or canvas keeps the native pointer valid.
        unsafe { Ok(WindowHandle::borrow_raw(window)) }
    }
}

#[cfg(feature = "wgpu")]
impl HasDisplayHandle for Target<'_> {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let (_window, display) = raw_handles(self.0)?;
        // SAFETY: as above.
        unsafe { Ok(DisplayHandle::borrow_raw(display)) }
    }
}

/// Trait for Window to provide native handle implementation.
#[cfg(feature = "wgpu")]
pub(crate) trait WindowNativeHandle {
    /// `None` when the platform will not give one up: a window that is not realised yet, or a
    /// display server this build cannot read a surface from.
    fn native_handle_impl(&self) -> Option<NativeWindowHandle>;
}

#[cfg(feature = "wgpu")]
impl WindowNativeHandle for Window {
    fn native_handle_impl(&self) -> Option<NativeWindowHandle> {
        #[cfg(target_os = "macos")]
        {
            let view_ptr = unsafe { ng_platform_window_get_content_view(self.handle()) };
            if view_ptr.is_null() {
                return None;
            }
            Some(NativeWindowHandle::MacOS { ns_view: view_ptr })
        }
        #[cfg(target_os = "windows")]
        {
            Some(NativeWindowHandle::Windows {
                hwnd: self.handle(),
            })
        }
        #[cfg(target_os = "linux")]
        {
            linux_window_handle_from_ptr(self.handle()).map(NativeWindowHandle::Linux)
        }
        #[cfg(target_os = "ios")]
        {
            Some(NativeWindowHandle::IOS {
                ui_view: self.handle(),
            })
        }
        #[cfg(target_os = "android")]
        {
            Some(NativeWindowHandle::Android {
                native_window: self.handle(),
            })
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux",
            target_os = "ios",
            target_os = "android"
        )))]
        {
            compile_error!("Unsupported platform for wgpu integration")
        }
    }
}

#[cfg(feature = "wgpu")]
impl Window {
    /// Create a wgpu surface from this window. Show the window first: on Wayland this waits, up to a
    /// second, for the compositor's first configure of it, before which no frame may be presented.
    ///
    /// # Errors
    ///
    /// `Unsupported` when the platform gives no handle wgpu takes: under X11, when aurea was built
    /// without the X11-XCB development files. `ElementOperationFailed` when wgpu refuses it.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    /// use wgpu::Instance;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// let instance = Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    /// let surface = window.create_wgpu_surface(&instance)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn create_wgpu_surface<'window>(
        &'window self,
        instance: &Instance,
    ) -> AureaResult<Surface<'window>> {
        let target = self.surface_target().ok_or(AureaError::unsupported(
            "a wgpu surface on this window: no handle (under X11, build with the X11-XCB development files)",
        ))?;
        // Wayland ends a client that puts a buffer on a window before the compositor's first
        // configure of it, so a frame presented right after `show` must wait for that
        #[cfg(target_os = "linux")]
        unsafe {
            ng_platform_window_await_configure(self.handle(), 1000);
        }
        instance
            .create_surface(SurfaceTarget::from(Target(target)))
            .map_err(|_| AureaError::ElementOperationFailed)
    }
}
