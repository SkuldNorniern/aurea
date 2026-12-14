//! Linear and radial gradients on the CPU canvas, with `fill_linear_gradient` and
//! `fill_radial_gradient`. Run with `cargo run --example canvas_gradient`.

use aurea::elements::{Orientation, Stack};
use aurea::render::{
    Canvas, Color, DrawingContext, GradientStop, LinearGradient, Point, RadialGradient, Rect,
    RendererBackend,
};
use aurea::{AureaResult, Container, Window};

const CANVAS_WIDTH: u32 = 640;
const CANVAS_HEIGHT: u32 = 480;

fn main() -> AureaResult<()> {
    let mut window = Window::new(
        "Canvas Gradient Demo",
        CANVAS_WIDTH as i32,
        CANVAS_HEIGHT as i32,
    )?;
    let canvas = Canvas::new(CANVAS_WIDTH, CANVAS_HEIGHT, RendererBackend::Cpu)?;
    canvas.set_background_color(Color::rgb(248, 248, 248));

    canvas.set_draw_callback(draw_gradient_scene)?;

    let mut main_box = Stack::new(Orientation::Vertical)?;
    main_box.set_padding(0)?;
    main_box.add_weighted(canvas, 1.0)?;
    window.set_content(main_box)?;
    window.run()?;

    Ok(())
}

fn draw_gradient_scene(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
    let linear = LinearGradient {
        start: Point::new(50.0, 50.0),
        end: Point::new(250.0, 250.0),
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(255, 100, 100),
            },
            GradientStop {
                offset: 0.5,
                color: Color::rgb(255, 255, 150),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(100, 100, 255),
            },
        ],
    };
    ctx.fill_linear_gradient(&linear, Rect::new(20.0, 20.0, 260.0, 260.0))?;

    let radial = RadialGradient {
        center: Point::new(450.0, 150.0),
        radius: 100.0,
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(200, 255, 200),
            },
            GradientStop {
                offset: 0.6,
                color: Color::rgb(80, 180, 80),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(20, 80, 20),
            },
        ],
    };
    ctx.fill_radial_gradient(&radial, Rect::new(350.0, 20.0, 200.0, 260.0))?;

    Ok(())
}
