//! Shapes, gradients and an app-made texture drawn through `Renderer` on a ZenGPU 2D surface.
//! Run with `cargo run --example zengpu_2d_displaylist --features zengpu`.

use aurea::{
    Window, WindowEvent,
    render::{
        Color, GpuTexture, Image, LinearGradient, Paint, Point, RadialGradient, Rect, Renderer,
        Sampling,
    },
};
use std::error::Error;
use zengpu::hal::{Format, GpuDevice, TexDim, TextureDesc, TextureUsage};

const W: u32 = 800;
const H: u32 = 600;

fn paint(r: u8, g: u8, b: u8, a: u8) -> Paint {
    Paint::new().color(Color::rgba(r, g, b, a))
}

fn test_image() -> Image {
    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;
    let mut data = vec![0; (WIDTH * HEIGHT * 4) as usize];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let i = ((y * WIDTH + x) * 4) as usize;
            let color = if ((x / 8) + (y / 8)) % 2 == 0 {
                [245, 245, 255, 255]
            } else {
                [65, 80, 145, 255]
            };
            data[i..i + 4].copy_from_slice(&color);
        }
    }
    Image::new((WIDTH, HEIGHT), data)
}

fn main() -> Result<(), Box<dyn Error>> {
    let window = Window::new("ZenGPU: DisplayList 2D", (W, H))?;

    // SAFETY: declared after `window`, so dropped before it
    let mut renderer = unsafe { window.create_zengpu_2d()? };
    eprintln!(
        "ZenGPU 2D surface: {}×{}",
        renderer.size().width,
        renderer.size().height
    );

    let image = test_image();
    let device = renderer.context().device();
    let app_texture = device.create_texture(TextureDesc {
        width: image.width,
        height: image.height,
        depth: 1,
        format: Format::Rgba8Unorm,
        usage: TextureUsage::SAMPLED | TextureUsage::TRANSFER_DST,
        samples: 1,
        dimension: TexDim::D2,
        mip_levels: 1,
        array_layers: 1,
    })?;
    device.upload_texture_data(app_texture, &image.data)?;
    let app_texture = GpuTexture::from_zengpu(app_texture, (image.width, image.height));
    let mut frame: u64 = 0;
    'main: loop {
        for event in window.poll_events() {
            match event {
                WindowEvent::CloseRequested => break 'main,
                WindowEvent::Resized { width, height, .. } => {
                    renderer.resize(width, height)?;
                }
                _ => {}
            }
        }

        frame += 1;
        if frame == 120 {
            window.set_size((1000, 700));
        }

        let mut ctx = renderer.begin_frame()?;
        ctx.clear(Color::rgb(20, 20, 28))?;
        ctx.draw_rect(
            Rect::new(40.0, 40.0, 200.0, 150.0),
            &paint(220, 50, 50, 255),
        )?;
        ctx.draw_rect(
            Rect::new(280.0, 40.0, 200.0, 150.0),
            &paint(50, 200, 80, 255),
        )?;
        ctx.draw_rect(
            Rect::new(520.0, 40.0, 200.0, 150.0),
            &paint(60, 120, 230, 255),
        )?;
        ctx.draw_rect(
            Rect::new(40.0, 230.0, 680.0, 120.0),
            &paint(240, 200, 40, 255),
        )?;
        ctx.draw_rect(
            Rect::new(120.0, 120.0, 480.0, 260.0),
            &paint(255, 255, 255, 110),
        )?;
        ctx.draw_circle(Point::new(240.0, 440.0), 60.0, &paint(255, 120, 160, 255))?;
        ctx.draw_circle(Point::new(440.0, 440.0), 80.0, &paint(120, 220, 255, 200))?;
        ctx.draw_rect(Rect::new(420.0, 420.0, 55.0, 55.0), &paint(35, 35, 48, 255))?;
        ctx.draw_rect(
            Rect::new(560.0, 360.0, 200.0, 180.0),
            &Paint::new().brush(
                LinearGradient::new(Point::new(560.0, 360.0), Point::new(760.0, 360.0))
                    .stop(0.0, Color::rgb(230, 60, 60))
                    .stop(0.5, Color::rgb(70, 220, 120))
                    .stop(1.0, Color::rgb(60, 90, 230)),
            ),
        )?;
        ctx.draw_rect(
            Rect::new(30.0, 360.0, 180.0, 180.0),
            &Paint::new().brush(
                RadialGradient::new(Point::new(120.0, 450.0), 90.0)
                    .stop(0.0, Color::rgb(250, 240, 140))
                    .stop(1.0, Color::rgb(40, 40, 60)),
            ),
        )?;
        ctx.draw_image_rect(&image, Rect::new(300.0, 390.0, 128.0, 128.0))?;
        ctx.draw_image_region(
            &image,
            Rect::new(16.0, 16.0, 32.0, 32.0),
            Rect::new(445.0, 415.0, 80.0, 80.0),
        )?;
        ctx.save()?;
        ctx.set_sampling(Sampling::Nearest)?;
        ctx.draw_image_region(
            &image,
            Rect::new(4.0, 4.0, 12.0, 12.0),
            Rect::new(810.0, 40.0, 160.0, 160.0),
        )?;
        ctx.restore()?;
        ctx.draw_texture(
            app_texture,
            Rect::new(0.0, 0.0, 0.5, 0.5),
            Rect::new(810.0, 230.0, 160.0, 160.0),
        )?;
        ctx.draw_rect(
            Rect::new(840.0, 290.0, 100.0, 40.0),
            &paint(255, 120, 160, 230),
        )?;
        ctx.draw_text(
            "Aurea GPU text",
            Point::new(275.0, 570.0),
            &paint(245, 245, 255, 255),
        )?;
        drop(ctx);
        renderer.end_frame()?;
    }

    Ok(())
}
