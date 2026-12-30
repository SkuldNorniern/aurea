//! Creates the window surface the ZenGPU renderer presents to.

use zengpu::hal::{
    Format, GraphicsDevice, PresentMode, Result, Surface, SurfaceConfig, WindowHandles,
};
use zengpu::native::{NativeDevice, NativeSurface};

use crate::types::PresentMode as Wait;
use aurea_raster::raster::blend::BlendSpace;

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

/// The surface format that mixes colours in `space`: sRGB for linear light, its plain twin for
/// the stored values.
pub(crate) fn window_format(space: BlendSpace) -> Format {
    match space {
        BlendSpace::Srgb => Format::Bgra8Unorm,
        _ => WINDOW_FORMAT,
    }
}

/// Remakes the swap chain of `surface` in `format`, waiting for the display as `mode` says.
pub fn set_format(surface: &NativeSurface, format: Format, mode: Wait) -> Result<()> {
    let (width, height) = surface.size();
    surface.configure(SurfaceConfig {
        format,
        width: width.max(1),
        height: height.max(1),
        present_mode: wait_mode(mode),
    })
}

/// Remakes the swap chain of `surface` to wait for the display as `mode` says.
pub fn set_present_mode(surface: &NativeSurface, mode: Wait) -> Result<()> {
    let (width, height) = surface.size();
    surface.configure(SurfaceConfig {
        format: surface.format(),
        width: width.max(1),
        height: height.max(1),
        present_mode: wait_mode(mode),
    })
}

fn wait_mode(mode: Wait) -> PresentMode {
    match mode {
        Wait::LowLatency => PresentMode::Mailbox,
        Wait::NoVsync => PresentMode::Immediate,
        _ => PresentMode::Fifo,
    }
}
