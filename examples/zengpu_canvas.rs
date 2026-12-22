//! A ZenGPU canvas under a native label in a window.
//! Run with `cargo run --example zengpu_canvas --features zengpu`.

use aurea::{
    AureaResult, Container, Window, WindowEvent,
    elements::{Label, Orientation, Stack},
    render::{Canvas, Color, Paint, Point, Rect, RendererBackend},
};

fn main() -> AureaResult<()> {
    let mut window = Window::new("Aurea - hosted ZenGPU canvas", (800, 600))?;
    let canvas = Canvas::new(800, 600, RendererBackend::ZenGpu)?;

    canvas.set_draw_callback(|ctx| {
        ctx.clear(Color::rgb(22, 24, 32))?;
        ctx.draw_rect(
            Rect::new(80.0, 80.0, 300.0, 180.0),
            &Paint::new().color(Color::rgb(85, 150, 255)),
        )?;
        ctx.draw_circle(
            Point::new(420.0, 300.0),
            110.0,
            &Paint::new().color(Color::rgba(255, 110, 160, 220)),
        )?;
        ctx.draw_rect(
            Rect::new(390.0, 270.0, 180.0, 90.0),
            &Paint::new().color(Color::rgb(40, 42, 54)),
        )?;
        Ok(())
    })?;

    let mut layout = Stack::new(Orientation::Vertical)?;
    layout.add(Label::new(
        "Native label above a compositor-hosted ZenGPU canvas",
    )?)?;
    layout.add_weighted(canvas, 1.0)?;
    window.set_content(layout)?;
    loop {
        for event in window.poll_events() {
            if matches!(event, WindowEvent::CloseRequested) {
                return Ok(());
            }
        }
        window.process_frames()?;
    }
}
