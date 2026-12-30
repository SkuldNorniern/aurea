//! Custom drawing. A [`Canvas`] is a native view an app draws on with a [`DrawingContext`], and
//! each shape is drawn with a [`Paint`].

mod canvas;
pub mod fonts;

#[cfg(feature = "ui-core")]
pub(crate) use canvas::draw_again;
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) use canvas::register_host_canvas;
pub(crate) use canvas::{
    notify_canvas_destroyed, redraw_canvases_in, release_frames_in, trim_renderers,
};

#[doc(hidden)]
pub use aurea_foundation::{AureaError, AureaResult};
#[allow(deprecated)]
pub use aurea_render::text::cache_stats;
pub use aurea_render::text::{
    FaceData, FaceId, FontBytes, GlyphCoverage, LayoutLine, LayoutOptions, LinePiece, ShapedGlyph,
    ShapedText, Synthetic, TextAlign, TextCacheLimits, TextCacheStats, TextCacheStatsSet,
    TextLayout, WordBreak, set_text_cache_limits, text_cache_limits, text_cache_stats,
};
pub use aurea_render::vector::{Icon, SvgError, VectorImage, parse_path_data};
pub use aurea_render::{
    BackdropFilter, BackdropPixels, BlendMode, BlendSpace, Brush, CacheKey, ClickCallback, Color,
    CommandKind, ConicGradient, Corners, CpuRasterizer, Dash, DisplayIndex, DisplayItem,
    DisplayList, DrawCommand, DrawingContext, Effect, Fallback, FillRule, Font, FontFeature,
    FontMetrics, FontStyle, FontVariation, FontWeight, FrameCounters, FrameOutcome, FrameOutput,
    FrameWaker, GlyphMask, GpuCacheLimits, GpuCacheStats, GpuFeatures, GpuFrameTimings, GpuTexture,
    GradientSpread, GradientStop, Hex, HoverCallback, Hsv, Image, ImageSet, Insets,
    InteractionRegistry, InteractiveId, KindTiming, LineCap, LineJoin, LinearGradient, NullContext,
    Paint, PaintStyle, Path, PathCommand, Point, PresentMode, RadialGradient, Rect, Renderer,
    RendererBackend, Sampling, Size, Surface, SurfaceInfo, TextMetrics, Transform, Viewport,
    YuvColors, YuvImage, YuvMatrix, YuvTransfer,
};
pub use aurea_render::{Picture, RgbaPixels};
pub use aurea_render::{
    face_data, face_synthetic, font_covers, font_metrics, font_synthetic, glyph_coverage,
    glyph_ink_rows, glyph_outline, layout_runs, layout_text, measure_text, shape_text, warm_text,
};
pub use aurea_runtime::{FrameCallbackId, FrameInfo, FrameScheduler, TickerId};
#[cfg(feature = "zengpu")]
pub use canvas::GpuFallback;
pub use canvas::{
    Canvas, CanvasId, Painter, WeakCanvas, request_canvas_redraw, request_canvas_redraw_at,
};

/// Plays Windows metafiles (WMF, EMF) as vector shapes and text.
pub mod metafile {
    pub use aurea_render::metafile::{draw, natural_size, rasterize};
}

#[cfg(feature = "wgpu")]
pub use aurea_render::WgpuRenderer;
#[cfg(feature = "zengpu")]
pub use aurea_render::{
    GpuChoice, GpuInfo, ZenGpuContext, ZenGpuImage, ZenGpuRenderer, ZenGpuVideoDecoder,
};
#[cfg(all(feature = "zengpu", feature = "ui-video"))]
pub(crate) use canvas::DefaultGpu;
