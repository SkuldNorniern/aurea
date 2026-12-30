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
//!     let mut renderer = CpuRasterizer::with_size((0, 0));
//!     renderer.init(Surface::Cpu, SurfaceInfo::with_size((320, 200), 2.0))?;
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
// the GPU renderer's shared half is crate-private, and idle with no backend built
#![cfg_attr(not(any(feature = "wgpu", feature = "zengpu")), allow(dead_code))]

extern crate alloc;

mod capabilities;
mod clock;
mod collections;
mod cpu;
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
mod recording;
mod renderer;
mod scene;
mod surface;
pub mod text;
mod types;
pub mod vector;
mod viewport;
mod yuv;

/// What the `aurea` crate needs from this one. No stability promise: it may change in any release.
#[doc(hidden)]
pub mod internal;

pub use aurea_raster::raster::blend::BlendSpace;
pub use aurea_video::{YuvColors, YuvMatrix, YuvTransfer};
pub use capabilities::{Fallback, GpuFeatures};
pub use cpu::{CommandKind, CpuRasterizer, FrameCounters, KindTiming, RgbaPixels};
pub use effect::{BackdropFilter, BackdropPixels, Effect};
pub use gpu::{GpuCacheLimits, GpuCacheStats, GpuFrameTimings};
pub use interaction::{ClickCallback, HoverCallback, InteractionRegistry};
pub use picture::Picture;
#[cfg(feature = "std")]
pub use recording::warm_text;
pub use recording::{
    NullContext, face_data, face_synthetic, font_covers, font_metrics, font_synthetic,
    glyph_coverage, glyph_ink_rows, glyph_outline, layout_runs, layout_text, measure_text,
    shape_text,
};
pub use renderer::{DrawingContext, FrameOutcome, FrameOutput, FrameWaker, Renderer};
pub use scene::command::DrawCommand;
pub use scene::display_list::{CacheKey, DisplayIndex, DisplayItem, DisplayList};
pub use surface::{Surface, SurfaceInfo};
pub use types::{
    BlendMode, Brush, Color, ConicGradient, Corners, Dash, FillRule, Font, FontFeature,
    FontMetrics, FontStyle, FontVariation, FontWeight, GlyphMask, GpuTexture, GradientSpread,
    GradientStop, Hex, Hsv, Image, ImageSet, Insets, InteractiveId, LineCap, LineJoin,
    LinearGradient, Paint, PaintStyle, Path, PathCommand, Point, PresentMode, RadialGradient, Rect,
    RendererBackend, Sampling, Size, TextMetrics, Transform,
};
pub use viewport::Viewport;
pub use yuv::YuvImage;

#[cfg(feature = "zengpu")]
pub use gpu::zengpu::{
    GpuChoice, GpuInfo, ZenGpuContext, ZenGpuImage, ZenGpuRenderer, ZenGpuVideoDecoder,
};

#[cfg(feature = "wgpu")]
pub use gpu::wgpu::WgpuRenderer;
