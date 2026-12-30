//! One triangle drawn with ZenGPU into an aurea window. Metal on macOS, Vulkan elsewhere.
//! Run with `cargo run --example zengpu_triangle --features zengpu`.

use std::{error::Error, result::Result as StdResult};
use zengpu::shader::{ZslShader, zsl_shader};
use {
    aurea::{Window, WindowEvent},
    zengpu::{
        hal::{
            Acquire, ColorAttachment, ColorTargetState, DepthState, DeviceRequest, Format, Frame,
            GpuAdapter, GpuDevice, GpuError, GraphicsDevice, GraphicsPipelineDesc, LoadOp,
            PresentMode, PrimitiveTopology, RasterState, RenderCommands, RenderPassDesc, Result,
            Surface, SurfaceConfig, Viewport, ViewportScissor,
        },
        native::{NativeInstance, shader},
    },
};

const VERT_ZSL: ZslShader = zsl_shader!(
    vertex vs(vi: vertex_index) -> f32x4 {
        let pos = [f32x2(-0.5, 0.5), f32x2(0.5, 0.5), f32x2(0.0, -0.5)]
        f32x4(pos[vi], 0.0, 1.0)
    }
);

const FRAG_ZSL: ZslShader = zsl_shader!(
    fragment fs() -> f32x4 {
        f32x4(0.1, 0.6, 1.0, 1.0)
    }
);

fn run() -> Result<()> {
    let window = Window::new("ZenGPU: Triangle", (800, 600))
        .map_err(|e| GpuError::Backend(format!("window: {e}")))?;

    let inst = NativeInstance::new_with_surface()?;
    let adapter = inst
        .request_graphics_adapter()
        .ok_or_else(|| GpuError::Backend("no GPU adapter found".into()))?;
    eprintln!("ZenGPU: {}", adapter.info().name);
    let device = adapter.open_graphics(DeviceRequest::default())?;

    // SAFETY: what is made from them is dropped before `window`
    let handles = unsafe { window.zengpu_handles() }
        .map_err(|e| GpuError::Backend(format!("window handle: {e:?}")))?;
    // the surface is in physical pixels, as the canvas draws
    let (w, h): (u32, u32) = window.canvas_size().into();
    let config = SurfaceConfig {
        format: Format::Bgra8Unorm,
        width: w,
        height: h,
        present_mode: PresentMode::Mailbox,
    };

    let surface = device.create_surface(&handles, config)?;

    let vert_shader = device.create_shader(shader(&VERT_ZSL)?)?;
    let frag_shader = device.create_shader(shader(&FRAG_ZSL)?)?;

    let pipeline = device.create_graphics_pipeline(GraphicsPipelineDesc {
        vertex_shader: vert_shader,
        fragment_shader: frag_shader,
        vertex_layouts: &[],
        topology: PrimitiveTopology::TriangleList,
        color_targets: &[ColorTargetState {
            format: config.format,
            blend: None,
        }],
        depth_format: None,
        depth: DepthState::default(),
        stencil: None,
        raster: RasterState::default(),
        samples: 1,
    })?;

    'main: loop {
        for event in window.poll_events() {
            match event {
                WindowEvent::CloseRequested => break 'main,
                WindowEvent::Resized {
                    canvas_width,
                    canvas_height,
                    ..
                } => {
                    let _ = surface.resize(canvas_width.max(1), canvas_height.max(1));
                }
                _ => {}
            }
        }

        let frame = match surface.acquire()? {
            Acquire::Frame(frame) => frame,
            Acquire::Skip => continue,
        };

        let mut list = device.create_command_list()?;
        list.begin_render_pass(&RenderPassDesc {
            color: &[ColorAttachment {
                target: frame.target(),
                load: LoadOp::clear_rgb(0.02, 0.02, 0.02),
                store: true,
                sample_after: false,
            }],
            depth: None,
        });
        list.set_pipeline(pipeline);
        let (sw, sh) = surface.size();
        list.set_viewport_scissor(ViewportScissor {
            viewport: Viewport {
                x: 0.0,
                y: 0.0,
                width: sw as f32,
                height: sh as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            },
            scissor: None,
        });
        list.draw(0..3, 0..1);
        list.end_render_pass();

        surface.present(frame, list)?;
    }

    Ok(())
}

fn main() -> StdResult<(), Box<dyn Error>> {
    run()?;
    Ok(())
}
