//! The native handle a GPU surface is made on.

use super::Window;
use crate::integration::NativeWindowHandle;

impl Window {
    /// The native window handle, for an external renderer. It does not borrow the window, so stop
    /// using it before the window closes. `None` when the platform gives none, as under X11 when
    /// aurea was built without the X11-XCB development files.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// let native_handle = window.native_handle();
    /// // Use native_handle with external rendering APIs
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "wgpu")]
    pub fn native_handle(&self) -> Option<NativeWindowHandle> {
        use crate::integration::wgpu::WindowNativeHandle;
        WindowNativeHandle::native_handle_impl(self)
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn surface_target(&self) -> Option<&NativeWindowHandle> {
        self.surface_handle.as_ref().as_ref()
    }
}
