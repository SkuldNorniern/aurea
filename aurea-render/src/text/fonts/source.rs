//! Which font file draws a request. Std only: a file has a path.

use crate::text::platform::{FontRef, PlatformTextRasterizer, get_platform_rasterizer};
use crate::types::{Font, FontStyle, FontWeight};
use aurea_foundation::sync::LazyLock;
use std::path::PathBuf;

static RASTERIZER: LazyLock<Box<dyn PlatformTextRasterizer>> =
    LazyLock::new(get_platform_rasterizer);

/// The font file text drawn in `family`, `weight` and `italic` comes from, and which face of the
/// file it is: the same pick as [`Font::new`](crate::types::Font::new) makes, registered fonts
/// and folders first, then the system's. `None` when the face has no file: a font from
/// [`register`](super::register) bytes, the built-in one, or where the platform has no such file.
///
/// ```
/// use aurea_render::text::fonts;
/// use aurea_render::types::FontWeight;
///
/// if let Some((path, _face)) = fonts::file_of("", FontWeight::Normal, false) {
///     assert!(path.is_file());
/// }
/// ```
pub fn file_of(family: &str, weight: FontWeight, italic: bool) -> Option<(PathBuf, u32)> {
    let style = if italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    let font = Font::new(family, 16.0)
        .with_weight(weight)
        .with_style(style);
    let rasterizer = RASTERIZER.as_ref();
    rasterizer.face_file(rasterizer.face(FontRef::from(&font)).ok()?)
}

/// The font file that draws `ch` in the default font, and which face of it: the default face's
/// own file when it has the glyph, else the fallback text drawing picks. `None` when no face
/// has the glyph, or the one that does has no file, as with [`file_of`].
///
/// ```
/// use aurea_render::text::fonts;
///
/// if let Some((path, _face)) = fonts::fallback_file('한') {
///     assert!(path.is_file());
/// }
/// ```
pub fn fallback_file(ch: char) -> Option<(PathBuf, u32)> {
    let font = Font::new("", 16.0);
    let font = FontRef::from(&font);
    let rasterizer = RASTERIZER.as_ref();
    let primary = rasterizer.face(font).ok()?;
    let face = rasterizer.face_for_char(font, primary, ch);
    if !rasterizer.face_data(face).ok()?.has_char(ch) {
        return None;
    }
    rasterizer.face_file(face)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::fonts::{TEST_GUARD, register};

    #[test]
    fn the_default_family_has_an_existing_file() {
        let Some((path, _)) = file_of("", FontWeight::Normal, false) else {
            return;
        };
        assert!(path.is_file(), "{path:?}");
    }

    #[test]
    fn hangul_comes_from_an_existing_file() {
        let Some((path, _)) = fallback_file('한') else {
            return;
        };
        assert!(path.is_file(), "{path:?}");
    }

    #[test]
    fn a_font_from_bytes_has_no_file() {
        let bytes: &'static [u8] = include_bytes!("../../../fonts/Tuffy.ttf");
        let _lock = TEST_GUARD.write();
        register(bytes).expect("Tuffy");
        assert_eq!(file_of("Tuffy", FontWeight::Normal, false), None);
    }
}
