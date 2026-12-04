//! With `std`: the platform's own rasterizer, and the bytes of font files.

#[cfg(all(windows, feature = "system-fonts"))]
use super::directwrite::DirectWriteRasterizer;
#[cfg(all(unix, feature = "system-fonts"))]
use super::mapped::Mapped;

use crate::text::glyph::FontBytes;
use crate::text::platform::PlatformTextRasterizer;
use std::fs::read;
use std::path::Path;
pub(crate) use std::path::PathBuf;
use std::sync::Arc;

/// The platform's own rasterizer, where it has one that draws the system's fonts.
#[cfg(all(windows, feature = "system-fonts"))]
pub(crate) fn native_rasterizer() -> Option<Box<dyn PlatformTextRasterizer>> {
    DirectWriteRasterizer::new()
        .ok()
        .map(|dw| Box::new(dw) as Box<dyn PlatformTextRasterizer>)
}

/// The platform's own rasterizer, where it has one that draws the system's fonts.
#[cfg(not(all(windows, feature = "system-fonts")))]
pub(crate) fn native_rasterizer() -> Option<Box<dyn PlatformTextRasterizer>> {
    None
}

/// Folders only the system writes to, and it replaces files rather than rewriting them, so a mapped
/// file there can't change. A CJK face is over 20 MB and most of it is never touched.
#[cfg(all(unix, feature = "system-fonts"))]
fn fixed_folders() -> &'static [&'static str] {
    #[cfg(target_os = "android")]
    {
        &["/system/", "/product/", "/system_ext/"]
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        &["/System/Library/"]
    }
    #[cfg(not(any(target_os = "android", target_os = "macos", target_os = "ios")))]
    {
        &["/usr/share/fonts/"]
    }
}

/// The bytes of a font file: mapped where it is a fixed system file, else read.
pub(crate) fn file_bytes(path: &Path) -> Option<FontBytes> {
    #[cfg(all(unix, feature = "system-fonts"))]
    if fixed_folders().iter().any(|root| path.starts_with(root))
        && let Some(mapped) = Mapped::open(path)
    {
        return Some(Arc::new(mapped));
    }
    Some(Arc::new(read(path).ok()?))
}
