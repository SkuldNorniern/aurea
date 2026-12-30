//! Linear and radial gradients on the CPU canvas, as a paint's brush. Run with `cargo run --example canvas_gradient`.

use aurea::elements::{Axis, Stack};
use aurea::render::{
    Canvas, Color, DrawingContext, LinearGradient, Paint, Point, RadialGradient, Rect,
    RendererBackend,
};
use aurea::{AureaResult, Container, Window};

const CANVAS_WIDTH: u32 = 640;
const CANVAS_HEIGHT: u32 = 480;

fn main() -> AureaResult<()> {
    let mut window = Window::new("Canvas Gradient Demo", (CANVAS_WIDTH, CANVAS_HEIGHT))?;
    let canvas = Canvas::new((CANVAS_WIDTH, CANVAS_HEIGHT), RendererBackend::Cpu)?;
    canvas.set_background_color(Color::rgb(248, 248, 248));

    canvas.set_draw_callback(draw_gradient_scene)?;

    let mut main_box = Stack::new(Axis::Column)?;
    main_box.set_padding(0)?;
    main_box.add_weighted(canvas, 1.0)?;
    window.set_content(main_box)?;
    window.run()?;

    Ok(())
}

fn draw_gradient_scene(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
    let linear = LinearGradient::new(Point::new(50.0, 50.0), Point::new(250.0, 250.0))
        .stop(0.0, Color::rgb(255, 100, 100))
        .stop(0.5, Color::rgb(255, 255, 150))
        .stop(1.0, Color::rgb(100, 100, 255));
    ctx.draw_rect(
        Rect::new(20.0, 20.0, 260.0, 260.0),
        &Paint::new().brush(linear.clone()),
    )?;

    let radial = RadialGradient::new(Point::new(450.0, 150.0), 100.0)
        .stop(0.0, Color::rgb(200, 255, 200))
        .stop(0.6, Color::rgb(80, 180, 80))
        .stop(1.0, Color::rgb(20, 80, 20));
    ctx.draw_rect(
        Rect::new(350.0, 20.0, 200.0, 260.0),
        &Paint::new().brush(radial.clone()),
    )?;

    Ok(())
}
