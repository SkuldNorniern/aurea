//! Without `std`: no files, so no font paths, no file bytes and no platform rasterizer.

use crate::text::glyph::FontBytes;
use crate::text::platform::PlatformTextRasterizer;
use alloc::boxed::Box;

/// A path to a font file. Without `std` there are no files, so no font is ever found by one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PathBuf;

/// The bytes of a font file. Without `std` there is no file to read.
pub(crate) fn file_bytes(_path: &PathBuf) -> Option<FontBytes> {
    None
}

/// The platform's own rasterizer. Without `std` there is none.
pub(crate) fn native_rasterizer() -> Option<Box<dyn PlatformTextRasterizer>> {
    None
}
