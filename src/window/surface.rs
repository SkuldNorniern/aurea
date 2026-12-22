//! The native handle a GPU surface is made on.

use super::Window;
use crate::integration::NativeWindowHandle;

impl Window {
    /// The native window handle, for an external renderer.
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
