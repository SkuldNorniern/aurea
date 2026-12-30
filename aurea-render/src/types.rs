//! Common types for rendering operations, gathered from where each one lives so `crate::types::*`
//! keeps reaching all of them.

pub use crate::geometry::Transform;
pub use crate::image::{GlyphMask, GpuTexture, Image, ImageSet, Sampling};
pub use crate::text::font::{
    Font, FontFeature, FontMetrics, FontStyle, FontVariation, FontWeight, TextMetrics,
};
pub use aurea_raster::geometry::corners::Corners;
pub use aurea_raster::geometry::insets::Insets;
pub use aurea_raster::geometry::path::{FillRule, Path, PathCommand};
pub use aurea_raster::geometry::point::Point;
pub use aurea_raster::geometry::rect::Rect;
pub use aurea_raster::geometry::size::Size;
pub use aurea_raster::paint::brush::Brush;
pub use aurea_raster::paint::color::{Color, Hex, Hsv};
pub use aurea_raster::paint::gradient::{
    ConicGradient, GradientSpread, GradientStop, LinearGradient, RadialGradient,
};
pub use aurea_raster::paint::{BlendMode, Dash, LineCap, LineJoin, Paint, PaintStyle};

/// Which renderer draws a canvas. Non-exhaustive: `ZenGpu` exists only with the `zengpu` feature,
/// and any crate in the build can turn that on.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum RendererBackend {
    /// CPU rasterizer: tiles, a display list, partial redraw.
    #[default]
    Cpu,
    /// ZenGPU, on Metal on macOS and Vulkan elsewhere. Needs the `zengpu` feature.
    #[cfg(feature = "zengpu")]
    ZenGpu,
}

/// How a GPU window waits for the display. Offscreen and CPU renderers ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PresentMode {
    /// Each frame waits for the next refresh. Two swap images, the least video memory.
    #[default]
    Vsync,
    /// The newest frame replaces a waiting one, no tearing. A third swap image, a frame of video
    /// memory more; where the platform lacks it, vsync.
    LowLatency,
    /// No wait; may tear. Where the platform lacks it, vsync.
    NoVsync,
}

/// An ID for an interactive shape, looked up on click and hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InteractiveId(pub u64);
