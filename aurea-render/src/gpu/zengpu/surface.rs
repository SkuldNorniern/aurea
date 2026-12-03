//! Creates the window surface the ZenGPU renderer presents to.

use zengpu::native::{NativeDevice, NativeSurface};
use zengpu::{Format, GraphicsDevice, PresentMode, Result, SurfaceConfig, WindowHandles};

/// The format a window surface asks for first.
pub(crate) const WINDOW_FORMAT: Format = Format::Bgra8UnormSrgb;

/// Create the painter's presentable surface. sRGB when the platform offers it, so blending runs in
/// linear light; the surface reports what it got.
pub fn create_surface(
    device: &NativeDevice,
    window: &WindowHandles,
    width: u32,
    height: u32,
) -> Result<NativeSurface> {
    device.create_surface(
        window,
        SurfaceConfig {
            format: WINDOW_FORMAT,
            width: width.max(1),
            height: height.max(1),
            present_mode: PresentMode::Mailbox,
        },
    )
}
