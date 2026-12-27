//! Installed fonts: the font folders and the faces in them, the generic and fallback families, the
//! platform's own rasterizer, and the bytes of font files. Without the `system-fonts` feature there
//! are none, and only registered fonts and the built-in one draw. Without `std` there are no files
//! at all.

#[cfg(all(windows, feature = "system-fonts"))]
mod directwrite;
#[cfg(all(windows, feature = "system-fonts"))]
mod dwrite;
#[cfg(all(windows, feature = "system-fonts"))]
mod dwrite_sys;
#[cfg(feature = "system-fonts")]
mod lookup;
#[cfg(all(unix, feature = "system-fonts"))]
mod mapped;
#[cfg(not(feature = "system-fonts"))]
mod none;
#[cfg(not(feature = "std"))]
mod off;
#[cfg(feature = "std")]
mod on;

#[cfg(feature = "system-fonts")]
pub(crate) use lookup::Installed;
#[cfg(all(test, feature = "system-fonts"))]
pub(crate) use lookup::fallback_stems;
#[cfg(not(feature = "system-fonts"))]
pub(crate) use none::Installed;

#[cfg(not(feature = "std"))]
pub(crate) use off::{PathBuf, file_bytes, native_rasterizer};
#[cfg(feature = "std")]
pub(crate) use on::{PathBuf, file_bytes, native_rasterizer};

use crate::types::FontVariation;
use alloc::sync::Weak;
use alloc::vec::Vec;

/// A font found by name: its file, which face of the file, and the variations to set.
pub(crate) struct Located {
    pub(crate) path: PathBuf,
    pub(crate) index: u32,
    pub(crate) variations: Vec<FontVariation>,
}

/// File bytes held weakly by the faces that use them.
pub(crate) type WeakBytes = Weak<dyn AsRef<[u8]> + Send + Sync>;
