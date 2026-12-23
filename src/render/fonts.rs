//! Fonts the app brings, and the ones installed on the system.

use aurea_render::internal::set_languages;
use aurea_render::text::fonts;
pub use aurea_render::text::fonts::*;

use crate::locale::locales;

/// The faces installed on the system, sorted by family, then weight, width and style, for a font
/// menu. [`InstalledFace::localized_family`] is in the first of [`locales`] the face has a name
/// in. The font folders are read once and kept, and a variable font is one face with its axis
/// ranges. Faces whose family starts with `.` are left out. Empty without the `system-fonts`
/// feature.
///
/// ```
/// for face in aurea::render::fonts::system_faces() {
///     assert!(face.weight.start() <= face.weight.end());
/// }
/// ```
pub fn system_faces() -> Vec<InstalledFace> {
    set_languages(&locales());
    fonts::system_faces()
}
