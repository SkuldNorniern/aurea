//! One generated image drawn whole, scaled, and cropped to a region, with `draw_image`,
//! `draw_image_rect` and `draw_image_region`. Run with `cargo run --example canvas_image`.

use aurea::elements::{Orientation, Stack};
use aurea::render::{
    Canvas, Color, DrawingContext, Image, Paint, PaintStyle, Point, Rect, RendererBackend,
};
use aurea::{AureaResult, Container, Window};

const CANVAS_WIDTH: u32 = 640;
const CANVAS_HEIGHT: u32 = 480;

fn main() -> AureaResult<()> {
    let mut window = Window::new(
        "Canvas Image Demo",
        CANVAS_WIDTH as i32,
        CANVAS_HEIGHT as i32,
    )?;
    let canvas = Canvas::new(CANVAS_WIDTH, CANVAS_HEIGHT, RendererBackend::Cpu)?;
    canvas.set_background_color(Color::rgb(248, 248, 248));

    canvas.set_draw_callback(draw_image_scene)?;

    let mut main_box = Stack::new(Orientation::Vertical)?;
    main_box.set_padding(0)?;
    main_box.add_weighted(canvas, 1.0)?;
    window.set_content(main_box)?;
    window.run()?;

    Ok(())
}

fn draw_image_scene(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
    let image = make_test_image();

    ctx.draw_image(&image, Point::new(20.0, 20.0))?;

    ctx.draw_image_rect(&image, Rect::new(220.0, 20.0, 120.0, 120.0))?;

    ctx.draw_image_region(
        &image,
        Rect::new(10.0, 10.0, 30.0, 30.0),
        Rect::new(360.0, 20.0, 90.0, 90.0),
    )?;

    let border = Paint::new()
        .color(Color::rgb(180, 180, 180))
        .style(PaintStyle::Stroke)
        .stroke_width(1.0);
    ctx.draw_rect(Rect::new(20.0, 20.0, 80.0, 80.0), &border)?;
    ctx.draw_rect(Rect::new(220.0, 20.0, 120.0, 120.0), &border)?;
    ctx.draw_rect(Rect::new(360.0, 20.0, 90.0, 90.0), &border)?;

    Ok(())
}

fn make_test_image() -> Image {
    const W: u32 = 80;
    const H: u32 = 80;
    let mut data = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let i = (y * W + x) as usize * 4;
            data[i] = u8::try_from(x * 3).expect("x < 80, so x*3 < 256");
            data[i + 1] = u8::try_from(y * 3).expect("y < 80, so y*3 < 256");
            data[i + 2] = 180;
            data[i + 3] = 255;
        }
    }
    Image::new(W, H, data)
}
