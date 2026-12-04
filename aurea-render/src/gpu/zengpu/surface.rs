//! Creates the window surface the ZenGPU renderer presents to.

use zengpu::native::{NativeDevice, NativeSurface};
use zengpu::{Format, GraphicsDevice, PresentMode, Result, Surface, SurfaceConfig, WindowHandles};

use crate::types::PresentMode as Wait;

/// The format a window surface asks for first.
pub(crate) const WINDOW_FORMAT: Format = Format::Bgra8UnormSrgb;

/// Create the painter's presentable surface. sRGB when the platform offers it, so blending runs in
/// linear light; the surface reports what it got. Vsync until [`set_present_mode`] says otherwise.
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
            present_mode: PresentMode::Fifo,
        },
    )
}

/// Remakes the swap chain of `surface` to wait for the display as `mode` says.
pub fn set_present_mode(surface: &NativeSurface, mode: Wait) -> Result<()> {
    let (width, height) = surface.size();
    surface.configure(SurfaceConfig {
        format: surface.format(),
        width: width.max(1),
        height: height.max(1),
        present_mode: match mode {
            Wait::LowLatency => PresentMode::Mailbox,
            Wait::NoVsync => PresentMode::Immediate,
            _ => PresentMode::Fifo,
        },
    })
}
