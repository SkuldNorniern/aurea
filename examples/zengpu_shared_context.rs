//! One ZenGPU context shared by the window and an offscreen target. The target is drawn into the
//! window once, then the program prints the sizes and exits. Run with
//! `cargo run --example zengpu_shared_context --features zengpu`.

use aurea::{
    Window,
    render::{GpuTexture, Rect, Renderer, ZenGpuContext},
};
use std::{error::Error, sync::Arc};
use zengpu::hal::Format;
use zengpu::native::NativeOffscreenTarget as OffscreenTarget;

fn main() -> Result<(), Box<dyn Error>> {
    let window = Window::new("Aurea - shared ZenGPU context", (1280, 720))?;
    let context = Arc::new(ZenGpuContext::new()?);

    // SAFETY: declared after `window`, so dropped before it
    let mut host_renderer = unsafe { window.create_zengpu_2d_with_context(Arc::clone(&context))? };
    let game_view = OffscreenTarget::new(context.device(), Format::Rgba8Unorm, 960, 540)?;
    let (gw, gh) = game_view.extent();
    let texture = GpuTexture::from_zengpu(game_view.texture_handle(), (gw, gh));

    let mut ctx = host_renderer.begin_frame()?;
    ctx.draw_texture(
        texture,
        Rect::new(0.0, 0.0, 1.0, 1.0),
        Rect::new(32.0, 32.0, 960.0, 540.0),
    )?;
    drop(ctx);
    host_renderer.end_frame()?;

    println!(
        "host={}x{}, embedded_view={gw}x{gh}, drawn on one GPU device without CPU readback",
        host_renderer.size().width,
        host_renderer.size().height,
    );
    Ok(())
}
