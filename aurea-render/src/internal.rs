//! Plumbing `aurea` reaches across the crate boundary for.

#[cfg(feature = "zengpu")]
pub use crate::gpu::zengpu::PreparedPipelines;
use crate::text;

/// Empties the text caches of the whole process, for a host told that memory is low.
///
/// ```
/// use aurea_render::{Color, CpuRasterizer, Paint, Point, internal, text};
///
/// CpuRasterizer::draw_offscreen(64, 32, 1.0, |ctx| {
///     ctx.draw_text("Hi", Point::new(4.0, 20.0), &Paint::new().color(Color::rgb(0, 0, 0)))
/// })?;
/// internal::trim_caches();
/// assert_eq!(text::cache_stats().mask.entries, 0);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn trim_caches() {
    text::trim_caches();
}
