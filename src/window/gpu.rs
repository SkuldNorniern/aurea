use super::Window;
#[cfg(target_os = "macos")]
use crate::ffi::ng_macos_window_use_metal_layer;
use crate::platform::handles::native_handle_from_window_ptr;
use crate::platform::zengpu::window_handles;
use crate::render::{ZenGpuContext, ZenGpuRenderer};
use crate::{AureaError, AureaResult};
use std::sync::Arc;
use zengpu::WindowHandles;

impl Window {
    /// Makes a ZenGPU 2D renderer that presents to this window, on a new GPU context. Use
    /// [`Self::create_zengpu_2d_with_context`] to share one context between renderers.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the window gives no native handles, or the
    /// GPU context or renderer cannot be made.
    ///
    /// ```rust,no_run
    /// # #[cfg(feature = "zengpu")]
    /// # fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// use aurea::Window;
    /// let window = Window::new("GPU", (800, 600))?;
    /// let mut renderer = window.create_zengpu_2d()?;
    /// # let _ = &mut renderer;
    /// # Ok(())
    /// # }
    /// ```
    pub fn create_zengpu_2d(&self) -> AureaResult<ZenGpuRenderer> {
        self.create_zengpu_2d_with_context(Arc::new(ZenGpuContext::new()?))
    }

    /// Makes a ZenGPU 2D renderer that presents to this window, on `context`. It takes the window's
    /// size and scale now. Sizes below 1 become 1, and a scale below 1 becomes 1.
    pub fn create_zengpu_2d_with_context(
        &self,
        context: Arc<ZenGpuContext>,
    ) -> AureaResult<ZenGpuRenderer> {
        let handles = self.zengpu_handles()?;
        let scale = self.scale_factor().max(1.0);
        let logical = self.size();
        ZenGpuRenderer::with_context(
            &handles,
            context,
            logical.width.max(1),
            logical.height.max(1),
            scale,
        )
    }

    /// The native window and display handles, for building a `zengpu` surface yourself. On macOS
    /// this first gives the window a Metal layer.
    pub fn zengpu_handles(&self) -> AureaResult<WindowHandles> {
        #[cfg(target_os = "macos")]
        if unsafe { ng_macos_window_use_metal_layer(self.handle) } != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        let native =
            native_handle_from_window_ptr(self.handle).ok_or(AureaError::ElementOperationFailed)?;
        window_handles(&native)
    }
}
