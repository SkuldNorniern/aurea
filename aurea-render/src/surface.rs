//! The native surface a renderer draws to, and the size it draws at.

use core::ffi::c_void;
use core::ptr::null_mut;

use aurea_foundation::{AureaError, AureaResult};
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
/// let info = SurfaceInfo::with_size((800, 600), 2.0).pixels((1600, 1200));
/// assert_eq!(info.pixel_size(), (1600, 1200));
/// ```
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct SurfaceInfo {
    /// Logical size.
    pub width: u32,
    /// Logical height.
    pub height: u32,
    /// Logical to device pixel scale. Below 1, NaN or infinite counts as 1.
    pub scale_factor: f32,
    /// The size in device pixels, when the platform knows it.
    pub pixels: Option<Size<u32>>,
}

impl SurfaceInfo {
    /// A surface of `size` logical pixels at `scale_factor`.
    pub fn with_size(size: impl Into<Size<u32>>, scale_factor: f32) -> Self {
        let Size { width, height } = size.into();
        Self {
            width,
            height,
            scale_factor,
            pixels: None,
        }
    }

    /// Old name of [`with_size`](Self::with_size).
    #[deprecated(since = "0.2.0", note = "use `with_size`")]
    pub fn new(width: u32, height: u32, scale_factor: f32) -> Self {
        Self::with_size((width, height), scale_factor)
    }

    /// The same surface, known to be `size` device pixels.
    #[must_use]
    pub fn pixels(mut self, size: impl Into<Size<u32>>) -> Self {
        self.pixels = Some(size.into());
        self
    }

    /// Old name of [`pixels`](Self::pixels).
    #[deprecated(since = "0.2.0", note = "use `pixels`")]
    #[must_use]
    pub fn with_pixels(self, width: u32, height: u32) -> Self {
        self.pixels((width, height))
    }

    /// The size in device pixels: [`Self::pixels`] when it fits the logical size (within a logical
    /// pixel of it times the scale), else the logical size times the scale.
    pub fn pixel_size(&self) -> Size<u32> {
        pixel_size(self.width, self.height, self.scale_factor, self.pixels).into()
    }
}

/// Most device pixels a renderer makes a frame for: 16384 by 16384, 1 GiB at four bytes each.
pub(crate) const MAX_PIXELS: usize = 16_384 * 16_384;

/// A scale factor as renderers take it: at least 1, and 1 for NaN or infinity.
pub(crate) fn scale_or_one(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() {
        scale_factor.max(1.0)
    } else {
        1.0
    }
}

/// The pixels of a `width` by `height` frame, or an error past [`MAX_PIXELS`].
pub(crate) fn frame_len((width, height): (u32, u32)) -> AureaResult<usize> {
    (width as usize)
        .checked_mul(height as usize)
        .filter(|&len| len <= MAX_PIXELS)
        .ok_or(AureaError::RenderingFailed)
}

pub(crate) fn pixel_size(
    width: u32,
    height: u32,
    scale_factor: f32,
    pixels: Option<Size<u32>>,
) -> (u32, u32) {
    let s = scale_or_one(scale_factor);
    let scaled = |logical: u32| logical as f32 * s;
    let fits =
        |device: u32, logical: u32| device > 0 && (device as f32 - scaled(logical)).abs() <= s;
    if let Some(Size {
        width: pw,
        height: ph,
    }) = pixels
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
        let info = SurfaceInfo::with_size((668, 400), 1.5).pixels((1001, 600));
        assert_eq!(info.pixel_size(), (1001, 600));
        assert_eq!(
            SurfaceInfo::with_size((668, 400), 1.5).pixel_size(),
            (1002, 600)
        );
        let stale = SurfaceInfo::with_size((668, 400), 1.5).pixels((500, 600));
        assert_eq!(stale.pixel_size(), (1002, 600));
        assert_eq!(SurfaceInfo::with_size((0, 0), 2.0).pixel_size(), (1, 1));
    }
}

#[cfg(test)]
mod size_limits {
    use super::SurfaceInfo;
    use crate::metafile;
    use crate::{CpuRasterizer, Picture, Renderer, Surface};

    #[test]
    fn a_scale_that_is_not_a_number_counts_as_one() {
        for scale in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -2.0, 0.0] {
            let info = SurfaceInfo::with_size((10, 20), scale);
            assert_eq!(info.pixel_size(), (10, 20), "{scale}");
            let mut raster = CpuRasterizer::with_size((0, 0));
            raster.init(Surface::Cpu, info).expect("init");
            assert_eq!(raster.scale_factor(), 1.0);
        }
    }

    #[test]
    fn a_frame_past_the_limit_is_an_error_not_an_allocation() {
        for size in [(60_000, 60_000), (u32::MAX, u32::MAX)] {
            let mut raster = CpuRasterizer::with_size(size);
            assert!(raster.pixels().is_empty());
            assert!(raster.begin_frame().is_err());
            assert!(CpuRasterizer::offscreen(size, 1.0, |_| Ok(())).is_err());
            assert!(Picture::record(size, 1.0, |_| Ok(())).is_err());
        }
        assert!(CpuRasterizer::offscreen((100, 100), 1e9, |_| Ok(())).is_err());
        assert!(metafile::rasterize(b"", (u32::MAX, u32::MAX)).is_err());
    }
}
