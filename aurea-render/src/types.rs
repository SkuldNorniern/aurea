//! Common types for rendering operations, gathered from where each one lives so `crate::types::*`
//! keeps reaching all of them.

pub use crate::geometry::Transform;
pub use crate::image::{GlyphMask, GpuTexture, Image, ImageSet, Sampling};
pub use crate::text::font::{
    Font, FontFeature, FontMetrics, FontStyle, FontVariation, FontWeight, TextMetrics,
};
pub use aurea_raster::geometry::corners::Corners;
pub use aurea_raster::geometry::path::{FillRule, Path, PathCommand};
pub use aurea_raster::geometry::point::Point;
pub use aurea_raster::geometry::rect::Rect;
pub use aurea_raster::paint::color::{Color, Hex, Hsv};
pub use aurea_raster::paint::gradient::{GradientStop, LinearGradient, RadialGradient};
pub use aurea_raster::paint::{BlendMode, Dash, LineCap, LineJoin, Paint, PaintStyle};

/// Which renderer draws a canvas.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum RendererBackend {
    /// CPU rasterizer (tile-based, display list, partial redraw).
    #[default]
    Cpu,
    /// ZenGPU Vulkan renderer hosted directly in the native canvas surface.
    #[cfg(feature = "zengpu")]
    ZenGpu,
}

/// Interactive element ID for hit testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InteractiveId(pub u64);
