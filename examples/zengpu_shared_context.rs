//! One ZenGPU context shared by the window and an offscreen target. The target is drawn into the
//! window once, then the program prints the sizes and exits. Run with
//! `cargo run --example zengpu_shared_context --features zengpu`.

use aurea::{
    Window,
    render::{GpuTexture, Rect, Renderer, ZenGpuContext},
};
use std::{error::Error, sync::Arc};
use zengpu::hal::{
    ColorAttachment, Format, GpuDevice, GraphicsDevice, LoadOp, RenderCommands, RenderPassDesc,
    TexDim, TextureDesc, TextureUsage,
};

fn main() -> Result<(), Box<dyn Error>> {
    let window = Window::new("Aurea - shared ZenGPU context", (1280, 720))?;
    let context = Arc::new(ZenGpuContext::new()?);

    // SAFETY: declared after `window`, so dropped before it
    let mut host_renderer = unsafe { window.create_zengpu_2d_with_context(Arc::clone(&context))? };
    let device = context.device();
    let (gw, gh) = (960, 540);
    let game_view = device.create_texture(TextureDesc {
        width: gw,
        height: gh,
        depth: 1,
        format: Format::Rgba8Unorm,
        usage: TextureUsage::RENDER_TARGET | TextureUsage::SAMPLED,
        samples: 1,
        dimension: TexDim::D2,
        mip_levels: 1,
        array_layers: 1,
    })?;
    let mut list = device.create_command_list()?;
    list.begin_render_pass(&RenderPassDesc {
        color: &[ColorAttachment {
            target: game_view.into(),
            load: LoadOp::clear_rgb(0.1, 0.3, 0.6),
            store: true,
        }],
        depth: None,
    });
    list.end_render_pass();
    device.submit_list(list, &[])?;
    let texture = GpuTexture::from_zengpu(game_view, (gw, gh));

    let mut ctx = host_renderer.begin_frame()?;
    ctx.draw_texture(
        texture,
        Rect::new(0.0, 0.0, 1.0, 1.0),
        Rect::new(32.0, 32.0, 960.0, 540.0),
    )?;
    drop(ctx);
    host_renderer.end_frame()?;
    device.destroy_texture(game_view);

    println!(
        "host={}x{}, embedded_view={gw}x{gh}, drawn on one GPU device without CPU readback",
        host_renderer.size().width,
        host_renderer.size().height,
    );
    Ok(())
}
