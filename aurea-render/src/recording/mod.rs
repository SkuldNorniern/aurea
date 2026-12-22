//! Records draw calls into a display list, and the text helpers that measure and shape for it.

mod context;
mod null;

pub(crate) use context::release_baked;
#[cfg(feature = "std")]
pub use context::warm_text;
pub use context::{
    RecordingContext, face_data, face_synthetic, font_covers, font_metrics, font_synthetic,
    glyph_coverage, glyph_ink_rows, glyph_outline, layout_runs, layout_text, measure_text,
    shape_text,
};
pub use null::NullContext;
