//! Drawing for Aurea: draw calls are recorded into a display list, which the CPU rasterizer or
//! a GPU backend draws. Apps normally reach it through `aurea::render`.
//!
//! Each frame: `begin_frame`, draw through the [`DrawingContext`], drop it, `end_frame`, then read
//! the pixels with `frame_output`.
//!
//! ```
//! use aurea_render::{
//!     Color, CpuRasterizer, DrawingContext, Paint, Point, Rect, Renderer, Surface, SurfaceInfo,
//! };
//!
//! fn main() -> aurea_foundation::AureaResult<()> {
//!     // 320 by 200 logical pixels at 2x: a 640 by 400 frame.
//!     let mut renderer = CpuRasterizer::new(0, 0);
//!     renderer.init(Surface::Cpu, SurfaceInfo::new(320, 200, 2.0))?;
//!
//!     let mut ctx = renderer.begin_frame()?;
//!     ctx.clear(Color::rgb(20, 20, 24))?;
//!     let card = Paint::new().color(Color::rgb(60, 120, 230));
//!     ctx.draw_round_rect(Rect::new(16.0, 16.0, 288.0, 80.0), 12.0, &card)?;
//!     let ink = Paint::new().color(Color::rgb(255, 255, 255));
//!     ctx.draw_text("Hello", Point::new(32.0, 64.0), &ink)?;
//!     drop(ctx);
//!
//!     renderer.end_frame()?;
//!     let frame = renderer.frame_output().expect("a frame");
//!     assert_eq!((frame.width, frame.height), (640, 400));
//!     Ok(())
//! }
//! ```

#![cfg_attr(not(any(feature = "std", test)), no_std)]
// Clippy flags const thread_locals on Android too.
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

extern crate alloc;

mod clock;
mod collections;
mod drawing;
mod effect;
mod frame;
mod geometry;
mod gpu;
mod image;
mod interaction;
mod memory;
pub mod metafile;
mod picture;
mod renderer;
mod scene;
mod surface;
mod types;
mod viewport;

pub mod capabilities;
pub mod cpu;
pub mod recording;
pub mod text;
pub mod vector;

pub use aurea_raster::raster::blend::BlendSpace;
pub use capabilities::{Fallback, GpuFeatures};
pub use cpu::{CommandKind, CpuRasterizer, FrameCounters, KindTiming, RgbaPixels};
pub use effect::{BackdropFilter, BackdropPixels, Effect};
pub use gpu::batch::{
    BackdropDraw, BackdropStep, BlendRun, DrawRef, GradientInstance, ImageDraw, ImageSource,
    RectInstance, RenderBatches, ShapeInstance, TextDraw,
};
pub use gpu::{
    FramePlan, Gpu2dBackend, Gpu2dRenderer, GpuCacheLimits, GpuCacheStats, GpuFrameTimings,
    GradientPlanEntry, ImagePlanEntry, PixelFormat, TextPlanEntry,
};
pub use interaction::*;
pub use picture::Picture;
pub use recording::NullContext;
pub use renderer::*;
pub use scene::command::DrawCommand;
pub use scene::display_list::*;
pub use surface::*;
pub use types::*;
pub use viewport::*;

#[cfg(feature = "zengpu")]
pub use gpu::zengpu::{
    self, GpuChoice, GpuInfo, PreparedPipelines, ZenGpuContext, ZenGpuImage, ZenGpuRenderer,
};

#[cfg(feature = "wgpu")]
pub use gpu::wgpu::{self as wgpu_backend, WgpuRenderer};
