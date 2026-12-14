//! Filled and stroked rects and circles, and a translucent rect, on the CPU canvas.
//! Run with `cargo run --example canvas_demo`.

use aurea::elements::{Orientation, Stack};
use aurea::render::{
    Canvas, Color, DrawingContext, Paint, PaintStyle, Point, Rect, RendererBackend,
};
use aurea::{AureaResult, Container, Window};

const CANVAS_WIDTH: u32 = 800;
const CANVAS_HEIGHT: u32 = 600;

fn main() -> AureaResult<()> {
    let mut window = Window::new(
        "Canvas Demo - CPU Rasterizer",
        CANVAS_WIDTH as i32,
        CANVAS_HEIGHT as i32,
    )?;

    let canvas = Canvas::new(CANVAS_WIDTH, CANVAS_HEIGHT, RendererBackend::Cpu)?;
    canvas.set_background_color(Color::rgb(240, 240, 240));

    canvas.set_draw_callback(draw_scene)?;

    let mut main_box = Stack::new(Orientation::Vertical)?;
    main_box.set_padding(0)?;
    main_box.add_weighted(canvas, 1.0)?;

    window.set_content(main_box)?;
    window.run()?;

    Ok(())
}

fn draw_scene(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
    let blue_fill = Paint::new()
        .color(Color::rgb(100, 150, 200))
        .style(PaintStyle::Fill);
    ctx.draw_rect(Rect::new(50.0, 50.0, 200.0, 150.0), &blue_fill)?;

    let red_stroke = Paint::new()
        .color(Color::rgb(200, 100, 100))
        .style(PaintStyle::Stroke)
        .stroke_width(3.0);
    ctx.draw_rect(Rect::new(300.0, 50.0, 200.0, 150.0), &red_stroke)?;

    let green_fill = Paint::new()
        .color(Color::rgb(100, 200, 100))
        .style(PaintStyle::Fill);
    ctx.draw_circle(Point::new(150.0, 300.0), 50.0, &green_fill)?;

    let orange_stroke = Paint::new()
        .color(Color::rgb(200, 150, 100))
        .style(PaintStyle::Stroke)
        .stroke_width(4.0);
    ctx.draw_circle(Point::new(400.0, 300.0), 60.0, &orange_stroke)?;

    let semi_transparent = Paint::new()
        .color(Color::rgba(150, 150, 255, 180))
        .style(PaintStyle::Fill);
    ctx.draw_rect(Rect::new(100.0, 400.0, 300.0, 100.0), &semi_transparent)?;

    let yellow_fill = Paint::new()
        .color(Color::rgb(255, 200, 100))
        .style(PaintStyle::Fill);
    ctx.draw_circle(Point::new(250.0, 450.0), 40.0, &yellow_fill)?;

    let border = Paint::new()
        .color(Color::rgb(50, 50, 50))
        .style(PaintStyle::Stroke)
        .stroke_width(2.0);
    ctx.draw_rect(
        Rect::new(0.0, 0.0, CANVAS_WIDTH as f32, CANVAS_HEIGHT as f32),
        &border,
    )?;

    Ok(())
}
