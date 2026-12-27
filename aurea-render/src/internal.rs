//! Plumbing `aurea` reaches across the crate boundary for.

#[cfg(feature = "zengpu")]
pub use crate::gpu::zengpu::PreparedPipelines;
use crate::text;
use crate::text::glyph::FontBytes;
use alloc::string::String;
use alloc::vec::Vec;

/// Empties the text caches of the whole process, for a host told that memory is low.
///
/// ```
/// use aurea_render::{Color, CpuRasterizer, Paint, Point, internal, text};
///
/// CpuRasterizer::offscreen((64, 32), 1.0, |ctx| {
///     ctx.draw_text("Hi", Point::new(4.0, 20.0), &Paint::new().color(Color::rgb(0, 0, 0)))
/// })?;
/// internal::trim_caches();
/// assert_eq!(text::text_cache_stats().mask.entries, 0);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn trim_caches() {
    text::trim_caches();
}

/// The registered fonts that go by the name `family`, each file once. They stay registered, so
/// their bytes stay where they are.
pub fn registered_fonts(family: &str) -> Vec<FontBytes> {
    text::fonts::registered(family)
}

/// Sets the user's UI languages, as tags such as `ko-KR`, for the names
/// [`text::fonts::system_faces`] gives.
pub fn set_languages(tags: &[String]) {
    #[cfg(feature = "system-fonts")]
    text::fonts::locale::set_wanted(tags);
    #[cfg(not(feature = "system-fonts"))]
    let _ = tags;
}
