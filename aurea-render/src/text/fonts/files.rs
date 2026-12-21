//! Fonts read from files. Std only: reading one needs the file system.

use super::add;
use crate::text::system::file_bytes;
use aurea_foundation::{AureaError, AureaResult};
use std::path::Path;

/// Adds a font from a file; see [`register`](super::register). A file in a folder the system keeps
/// read-only is mapped, not read.
///
/// ```
/// use aurea_render::text::fonts;
///
/// let families = fonts::register_file("fonts/Tuffy.ttf")?;
/// assert_eq!(families, ["Tuffy"]);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
///
/// # Errors
///
/// [`AureaError::InvalidFont`] when the file cannot be read or holds no font.
pub fn register_file(path: impl AsRef<Path>) -> AureaResult<Vec<String>> {
    let path = path.as_ref();
    add(
        &file_bytes(path).ok_or(AureaError::InvalidFont)?,
        Some(&path.to_path_buf()),
    )
}

#[cfg(test)]
mod tests {
    use super::register_file;
    use aurea_foundation::AureaError;

    #[test]
    fn a_missing_file_is_an_invalid_font() {
        assert!(matches!(
            register_file("__no_such_font__.ttf"),
            Err(AureaError::InvalidFont)
        ));
    }
}
