//! The native surface a renderer draws to, and the size it draws at.

use core::ffi::c_void;
use core::ptr::null_mut;

use aurea_math::round;
use aurea_raster::geometry::size::Size;
use aurea_raster::numeric::f32_to_u32_clamped;

/// Platform-specific surface types.
///
/// ```
/// use aurea_render::Surface;
///
/// let target = Surface::Cpu;
/// assert!(matches!(target, Surface::Cpu));
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum Surface {
    /// CPU rasterizer target, with no native surface object.
    Cpu,
    /// macOS Metal layer.
    Metal {
        /// `CAMetalLayer` pointer.
        layer: *mut c_void,
    },
    /// Vulkan surface.
    Vulkan {
        /// `VkSurfaceKHR` handle.
        surface: *mut c_void,
    },
    /// DirectX swap chain.
    DirectX {
        /// `IDXGISwapChain` pointer.
        swap_chain: *mut c_void,
    },
}

impl Surface {
    /// The raw handle the variant holds. Null for [`Surface::Cpu`].
    pub fn handle(&self) -> *mut c_void {
        match self {
            Surface::Cpu => null_mut(),
            Surface::Metal { layer } => *layer,
            Surface::Vulkan { surface } => *surface,
            Surface::DirectX { swap_chain } => *swap_chain,
        }
    }
}

/// A surface's logical size and scale, and its device size when the platform gives one.
///
/// ```
/// use aurea_render::SurfaceInfo;
///
/// let info = SurfaceInfo::new(800, 600, 2.0).pixels((1600, 1200));
/// assert_eq!(info.pixel_size(), (1600, 1200));
/// ```
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct SurfaceInfo {
    /// Logical size.
    pub width: u32,
    /// Logical height.
    pub height: u32,
    /// Logical to device pixel scale.
    pub scale_factor: f32,
    /// The size in device pixels, when the platform knows it.
    pub pixels: Option<(u32, u32)>,
}

impl SurfaceInfo {
    /// A surface `width` by `height` logical pixels at `scale_factor`.
    pub fn new(width: u32, height: u32, scale_factor: f32) -> Self {
        Self {
            width,
            height,
            scale_factor,
            pixels: None,
        }
    }

    /// The same surface, known to be `width` by `height` device pixels.
    #[must_use]
    pub fn pixels(mut self, size: impl Into<Size<u32>>) -> Self {
        let Size { width, height } = size.into();
        self.pixels = Some((width, height));
        self
    }

    /// Old name of [`pixels`](Self::pixels).
    #[deprecated(note = "use `pixels`")]
    #[must_use]
    pub fn with_pixels(self, width: u32, height: u32) -> Self {
        self.pixels((width, height))
    }

    /// The size in device pixels: [`Self::pixels`] when it fits the logical size (within a logical
    /// pixel of it times the scale), else the logical size times the scale.
    pub fn pixel_size(&self) -> (u32, u32) {
        pixel_size(self.width, self.height, self.scale_factor, self.pixels)
    }
}

pub(crate) fn pixel_size(
    width: u32,
    height: u32,
    scale_factor: f32,
    pixels: Option<(u32, u32)>,
) -> (u32, u32) {
    let s = scale_factor.max(1.0);
    let scaled = |logical: u32| logical as f32 * s;
    let fits =
        |device: u32, logical: u32| device > 0 && (device as f32 - scaled(logical)).abs() <= s;
    if let Some((pw, ph)) = pixels
        && fits(pw, width)
        && fits(ph, height)
    {
        return (pw, ph);
    }
    (
        f32_to_u32_clamped(round(scaled(width))).max(1),
        f32_to_u32_clamped(round(scaled(height))).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_pixels_win_when_they_fit() {
        let info = SurfaceInfo::new(668, 400, 1.5).pixels((1001, 600));
        assert_eq!(info.pixel_size(), (1001, 600));
        assert_eq!(SurfaceInfo::new(668, 400, 1.5).pixel_size(), (1002, 600));
        let stale = SurfaceInfo::new(668, 400, 1.5).pixels((500, 600));
        assert_eq!(stale.pixel_size(), (1002, 600));
        assert_eq!(SurfaceInfo::new(0, 0, 2.0).pixel_size(), (1, 1));
    }
}
