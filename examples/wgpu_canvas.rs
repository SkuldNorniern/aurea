//! A wgpu surface on a canvas. Run with `cargo run --example wgpu_canvas --features wgpu`.

use aurea::elements::{Orientation, Stack};
use aurea::render::{Canvas, RendererBackend};
use aurea::{Container, Window};
use std::error::Error;
use wgpu::{Instance, InstanceDescriptor};

fn main() -> Result<(), Box<dyn Error>> {
    let mut window = Window::new("WGPU Canvas", (800, 600))?;
    let canvas = Canvas::new(800, 600, RendererBackend::Cpu)?;
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let surface_canvas = canvas.clone();
    let _surface = surface_canvas.create_wgpu_surface(&instance)?;

    let mut layout = Stack::new(Orientation::Vertical)?;
    layout.set_padding(0)?;
    layout.add_weighted(canvas, 1.0)?;
    window.set_content(layout)?;
    window.run()?;
    Ok(())
}
