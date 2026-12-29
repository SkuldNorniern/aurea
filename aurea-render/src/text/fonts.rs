//! Fonts an app brings itself, for canvas text on every platform. Native widgets keep the system's.
//!
//! ```no_run
//! # use aurea_render::text::fonts;
//! let families = fonts::register(include_bytes!("../../fonts/Tuffy.ttf"))?;
//! fonts::set_default_family(&families[0]);
//! # Ok::<(), aurea_foundation::AureaError>(())
//! ```
//!
//! A file or a folder of files works the same, and the names come back to build a font with:
//!
//! ```no_run
//! # use aurea_render::{Font, text::fonts};
//! let names = fonts::register_file("fonts/Tuffy.ttf")?;
//! let font = Font::new(&names[0], 14.0);
//! fonts::register_folder("fonts")?;
//! # Ok::<(), aurea_foundation::AureaError>(())
//! ```
//!
//! After that `Font::new("Tuffy", 14.0)` draws it, and any text a font has no glyph for looks here
//! before the system's fallbacks. A variable font with a `wght` axis gives every weight.
//! [`unregister`] takes a family out again and frees it.
//!
//! Without the `system-fonts` feature there are no system fallbacks: only registered fonts and
//! the built-in one draw.

#[cfg(feature = "std")]
mod files;
#[cfg(feature = "std")]
mod folder;
#[cfg(feature = "system-fonts")]
pub(crate) mod locale;
#[cfg(feature = "std")]
mod source;
#[cfg(feature = "std")]
pub use files::register_file;
#[cfg(feature = "std")]
#[allow(deprecated)]
pub use folder::{add_folder, register_folder};
#[cfg(feature = "std")]
pub use source::{FontFile, fallback_file, file_of};

use alloc::borrow::{Cow, ToOwned};
use alloc::string::{String, ToString};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use aurea_foundation::sync::PoisonError;
use aurea_foundation::sync::{LazyLock, Mutex};
use core::sync::atomic::{AtomicUsize, Ordering};
#[cfg(test)]
use std::sync::RwLock;

use core::ops::RangeInclusive;

use aurea_foundation::{AureaError, AureaResult};
use calamus::table::name::{
    FAMILY, FULL, POSTSCRIPT, SUBFAMILY, TYPOGRAPHIC_FAMILY, TYPOGRAPHIC_SUBFAMILY,
};
use calamus::{Font as OurFont, Style, woff};

use crate::text::color::colored;
use crate::text::glyph::{FaceData, FontBytes};
use crate::text::platform::{FontRef, get_platform_rasterizer};
use crate::text::system::{Installed, PathBuf};
use crate::types::{FontStyle, FontVariation};

const WGHT: [u8; 4] = *b"wght";
const WDTH: [u8; 4] = *b"wdth";

/// Words a face name may end with and still be the plain face: "bolditalicmt" is style only.
const STYLE_WORDS: &[&str] = &[
    "regular",
    "roman",
    "book",
    "normal",
    "plain",
    "italic",
    "oblique",
    "medium",
    "light",
    "thin",
    "hairline",
    "bold",
    "black",
    "heavy",
    "semibold",
    "demibold",
    "extrabold",
    "ultrabold",
    "extralight",
    "ultralight",
    "semilight",
    "mt",
];

/// Whether `rest`, normalised, is only style words.
fn is_style(rest: &str) -> bool {
    rest.is_empty()
        || STYLE_WORDS
            .iter()
            .any(|word| rest.strip_prefix(word).is_some_and(is_style))
}

/// Whether the normalised `name` is `want` and words beyond its style: "osakamono" for "osaka".
#[cfg(feature = "system-fonts")]
fn qualified(name: &str, want: &str) -> bool {
    name.strip_prefix(want)
        .is_some_and(|rest| !rest.is_empty() && !is_style(rest))
}

/// What a face's own tables say about it: what it is called and how it looks.
pub(crate) struct FaceInfo {
    /// The typographic family (name id 16), else the legacy one.
    pub(crate) family: String,
    /// The legacy family (id 1) when it differs from `family`: "Aptos Display" for "Aptos".
    pub(crate) legacy: Option<String>,
    /// The style inside the typographic family (id 17), else inside the legacy one (id 2).
    #[cfg_attr(not(feature = "system-fonts"), allow(dead_code))]
    subfamily: String,
    /// In a typographic family only as an optical or width variant, like "Display": its style
    /// is more than style words.
    variant: bool,
    /// The legacy family (id 1) in the languages but English, as Windows language ids.
    #[cfg(feature = "system-fonts")]
    legacy_local: Vec<(u16, String)>,
    /// The same for the typographic family (id 16).
    #[cfg(feature = "system-fonts")]
    typographic_local: Vec<(u16, String)>,
    /// Normalised family, full and PostScript names, in every language the font has them.
    names: Vec<String>,
    /// Normalised full and PostScript names, English or the first: a style word of another
    /// language, "Negrita", is not a word beyond the style.
    #[cfg(feature = "system-fonts")]
    full: Vec<String>,
    /// Fixed pitch by the post table or the panose proportion.
    #[cfg(feature = "system-fonts")]
    fixed_pitch: bool,
    /// Only a symbol cmap, as dingbat and ornament faces have.
    #[cfg(feature = "system-fonts")]
    symbol: bool,
    weight: f32,
    width: f32,
    italic: bool,
    #[cfg_attr(not(feature = "system-fonts"), allow(dead_code))]
    style: Style,
    weights: Option<(f32, f32)>,
    #[cfg_attr(not(feature = "system-fonts"), allow(dead_code))]
    widths: Option<(f32, f32)>,
}

impl FaceInfo {
    /// The face at `index` of a font file, or `None` past its last face.
    pub(crate) fn read(contents: &[u8], index: u32) -> Option<Self> {
        let font = OurFont::from_index(contents, index).ok()?;
        let table = font.name()?;
        let english = |id| table.english_or_first(id).map(|name| name.to_string());
        let typographic = english(TYPOGRAPHIC_FAMILY);
        let legacy = english(FAMILY);
        let subfamily = english(TYPOGRAPHIC_SUBFAMILY)
            .or_else(|| english(SUBFAMILY))
            .unwrap_or_default();
        let variant = typographic.is_some()
            && english(TYPOGRAPHIC_SUBFAMILY).is_some_and(|style| !is_style(&normalise(&style)));
        let family = typographic.or_else(|| legacy.clone())?;
        let legacy = legacy.filter(|name| *name != family);
        let mut names: Vec<String> = [TYPOGRAPHIC_FAMILY, FAMILY, FULL, POSTSCRIPT]
            .into_iter()
            .flat_map(|id| table.strings(id))
            .map(|name| normalise(&name.to_string()))
            .collect();
        names.sort_unstable();
        names.dedup();
        #[cfg(feature = "system-fonts")]
        let full: Vec<String> = [FULL, POSTSCRIPT]
            .into_iter()
            .filter_map(english)
            .map(|name| normalise(&name))
            .collect();
        // PANOSE proportion 9 is monospaced.
        #[cfg(feature = "system-fonts")]
        let fixed_pitch = font.post().is_some_and(|post| post.is_fixed_pitch())
            || font.os2().is_some_and(|os2| os2.panose()[3] == 9);
        #[cfg(feature = "system-fonts")]
        let local = |id| locale::non_english(&table, id);
        let attributes = font.attributes();
        let weights = font
            .fvar()
            .and_then(|fvar| fvar.axis(WGHT))
            .map(|axis| (axis.min, axis.max));
        // The axis is in percent of normal width; the class is a ratio.
        let widths = font
            .fvar()
            .and_then(|fvar| fvar.axis(WDTH))
            .map(|axis| (axis.min / 100.0, axis.max / 100.0));
        Some(Self {
            family,
            legacy,
            subfamily,
            variant,
            #[cfg(feature = "system-fonts")]
            legacy_local: local(FAMILY),
            #[cfg(feature = "system-fonts")]
            typographic_local: local(TYPOGRAPHIC_FAMILY),
            names,
            #[cfg(feature = "system-fonts")]
            full,
            #[cfg(feature = "system-fonts")]
            fixed_pitch,
            #[cfg(feature = "system-fonts")]
            symbol: font.cmap().is_some_and(|cmap| cmap.is_symbol()),
            weight: attributes.weight,
            width: attributes.width,
            italic: !matches!(attributes.style, Style::Normal),
            style: attributes.style,
            weights,
            widths,
        })
    }

    /// Whether the face goes by `name`, normalised.
    pub(crate) fn is_named(&self, name: &str) -> bool {
        self.names.iter().any(|own| own == name)
    }

    /// Whether the face is a variant of the family `want`, normalised, rather than its plain
    /// face: Aptos Display is one of Aptos, but is Aptos Display itself.
    pub(crate) fn is_variant(&self, want: &str) -> bool {
        self.variant && self.legacy.as_deref().map(normalise).as_deref() != Some(want)
    }

    /// What the face is called to pick it from a list, and how it looks, with the family named in
    /// the first of the language ids `wanted` it has.
    #[cfg(feature = "system-fonts")]
    pub(crate) fn describe_in(&self, wanted: &[u16]) -> InstalledFace {
        let range = |axis: Option<(f32, f32)>, one: f32| axis.map_or(one..=one, |(a, b)| a..=b);
        let shown = self.legacy.clone().unwrap_or_else(|| self.family.clone());
        InstalledFace {
            family: shown.clone(),
            typographic_family: self.family.clone(),
            localized_family: locale::pick(wanted, &self.legacy_local)
                .or_else(|| locale::pick(wanted, &self.typographic_local))
                .map_or_else(|| shown.clone(), ToOwned::to_owned),
            subfamily: self.subfamily.clone(),
            weight: range(self.weights, self.weight),
            width: range(self.widths, self.width),
            style: match self.style {
                Style::Italic => FaceStyle::Italic,
                Style::Oblique => FaceStyle::Oblique,
                _ => FaceStyle::Normal,
            },
        }
    }

    /// A face with a family and full name and nothing else read from a file.
    #[cfg(all(test, feature = "system-fonts"))]
    pub(crate) fn synthetic(family: &str, full: &str, fixed_pitch: bool, symbol: bool) -> Self {
        let full = normalise(full);
        Self {
            family: family.to_owned(),
            legacy: None,
            subfamily: String::new(),
            variant: false,
            legacy_local: Vec::new(),
            typographic_local: Vec::new(),
            names: vec![normalise(family), full.clone()],
            full: vec![full],
            fixed_pitch,
            symbol,
            weight: 400.0,
            width: 1.0,
            italic: false,
            style: Style::Normal,
            weights: None,
            widths: None,
        }
    }

    /// Where the face stands for the request `want`, normalised; lower sorts first. The family's
    /// own name, then not a variant of it, then no words beyond the request, then a text cmap,
    /// then the pitch asked for: a request with "mono" in it wants fixed pitch.
    #[cfg(feature = "system-fonts")]
    pub(crate) fn plainness(&self, want: &str) -> [bool; 5] {
        [
            normalise(&self.family) != want
                && self.legacy.as_deref().map(normalise).as_deref() != Some(want),
            self.is_variant(want),
            self.full.iter().any(|name| qualified(name, want)),
            self.symbol,
            self.fixed_pitch != want.contains("mono"),
        ]
    }

    /// How far the face is from what `font` asks for; lower is closer. Style comes first, then
    /// normal width, then weight.
    pub(crate) fn distance(&self, font: FontRef) -> f32 {
        let want = f32::from(font.weight.number());
        let weight = match self.weights {
            Some((min, max)) => want.clamp(min, max),
            None => self.weight,
        };
        let style = if self.italic == (font.style == FontStyle::Italic) {
            0.0
        } else {
            1000.0
        };
        style + (self.width - 1.0).abs() * 500.0 + (weight - want).abs()
    }

    /// The axis positions that draw `font` in this face: its own, and its weight when the face
    /// has that axis and it did not pick a place on it.
    pub(crate) fn variations(&self, font: FontRef) -> Vec<FontVariation> {
        let mut out = font.variations.to_vec();
        if let Some((min, max)) = self.weights
            && !out.iter().any(|v| v.tag == WGHT)
        {
            out.push(FontVariation {
                tag: WGHT,
                value: f32::from(font.weight.number()).clamp(min, max),
            });
        }
        out
    }
}

/// One face of a registered font.
pub(crate) struct Face {
    pub(crate) id: u32,
    pub(crate) bytes: FontBytes,
    pub(crate) index: u32,
    pub(crate) info: FaceInfo,
    /// The file it was read from, when it came from one.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) path: Option<PathBuf>,
    data: FaceData,
    /// Whether it keeps color pictures.
    color: bool,
}

impl Face {
    fn read(id: u32, bytes: &FontBytes, index: u32) -> Option<Self> {
        let contents: &[u8] = (**bytes).as_ref();
        let data = FaceData::new(bytes.clone(), index, &[])?;
        Some(Self {
            id,
            bytes: bytes.clone(),
            index,
            info: FaceInfo::read(contents, index)?,
            path: None,
            color: colored(&data),
            data,
        })
    }
}

#[derive(Default)]
struct Registry {
    faces: Vec<Arc<Face>>,
    /// The id of the next face. Never reused, so a face taken out is not mistaken for a later one.
    next: u32,
    default: Option<String>,
    /// Normalised families whose bold is never made up from a lighter face.
    plain_bold: Vec<String>,
}

impl Registry {
    fn add(&mut self, bytes: &FontBytes, path: Option<&PathBuf>) -> AureaResult<Vec<String>> {
        let contents: &[u8] = (**bytes).as_ref();
        let unpacked: FontBytes;
        let bytes = if woff::is_woff(contents) {
            unpacked = Arc::new(woff::decode(contents).map_err(|_| AureaError::InvalidFont)?);
            &unpacked
        } else {
            bytes
        };
        let mut families = Vec::new();
        let mut added = Vec::new();
        for index in 0.. {
            let Some(mut face) = Face::read(self.next, bytes, index) else {
                break;
            };
            self.next = self.next.checked_add(1).ok_or(AureaError::InvalidFont)?;
            face.path = path.cloned();
            for name in [Some(&face.info.family), face.info.legacy.as_ref()]
                .into_iter()
                .flatten()
            {
                if !families.contains(name) {
                    families.push(name.clone());
                }
            }
            added.push(Arc::new(face));
        }
        if added.is_empty() {
            return Err(AureaError::InvalidFont);
        }
        self.faces.append(&mut added);
        Ok(families)
    }

    /// Takes out the faces of the family `want`, normalised, and gives their ids.
    fn remove(&mut self, want: &str) -> Vec<u32> {
        let mut gone = Vec::new();
        self.faces.retain(|face| {
            let mut families = [Some(&face.info.family), face.info.legacy.as_ref()]
                .into_iter()
                .flatten();
            let keep = !families.any(|name| normalise(name) == want);
            if !keep {
                gone.push(face.id);
            }
            keep
        });
        gone
    }

    fn find(&self, font: FontRef) -> Option<Arc<Face>> {
        let family = match (is_default(font.family), &self.default) {
            (true, Some(default)) => default.as_str(),
            (true, None) => return None,
            (false, _) => font.family,
        };
        let want = normalise(family);
        closest(
            self.faces.iter().filter(|f| f.info.is_named(&want)),
            font,
            Some(&want),
        )
    }

    fn covering(&self, font: FontRef, ch: char) -> Option<Arc<Face>> {
        closest(
            self.faces.iter().filter(|f| f.data.has_char(ch)),
            font,
            None,
        )
    }

    fn covering_in_color(&self, font: FontRef, ch: char) -> Option<Arc<Face>> {
        let faces = self.faces.iter();
        closest(faces.filter(|f| f.color && f.data.has_char(ch)), font, None)
    }
}

/// The face nearest `font`'s style, one that is not a variant of the family `want` first. Of faces
/// equally near, the one registered last, so a font registered later stands in for one with the
/// same names, as a later CSS `@font-face` does.
fn closest<'a>(
    faces: impl DoubleEndedIterator<Item = &'a Arc<Face>>,
    font: FontRef,
    want: Option<&str>,
) -> Option<Arc<Face>> {
    let variant = |face: &Face| want.is_some_and(|want| face.info.is_variant(want));
    faces
        .rev()
        .min_by(|a, b| {
            variant(a)
                .cmp(&variant(b))
                .then_with(|| a.info.distance(font).total_cmp(&b.info.distance(font)))
        })
        .cloned()
}

fn is_default(family: &str) -> bool {
    family.is_empty()
        || ["sans", "sans-serif", "system-ui", "ui-sans-serif"]
            .iter()
            .any(|name| family.eq_ignore_ascii_case(name))
}

pub(crate) fn normalise(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);
static GENERATION: AtomicUsize = AtomicUsize::new(0);
static KEEPERS: Mutex<Vec<Weak<dyn Keeper>>> = Mutex::new(Vec::new());

/// What holds faces built from registered fonts, one per rasterizer.
pub(crate) trait Keeper: Send + Sync {
    /// Drops what was built from the registered faces `gone`. They are out of the registry by now.
    fn forget(&self, gone: &[u32]);
}

/// Has `keeper` told of the faces that go, while it lives.
pub(crate) fn watch<K: Keeper + 'static>(keeper: &Arc<K>) {
    let weak = Arc::downgrade(keeper);
    let mut keepers = KEEPERS.lock().unwrap_or_else(PoisonError::into_inner);
    keepers.retain(|keeper| keeper.strong_count() > 0);
    keepers.push(weak);
}

/// Adds a font from its bytes: `.ttf`, `.otf`, `.ttc` or `.woff`. `include_bytes!` is not copied,
/// WOFF is unpacked once. Returns the family names it holds, for
/// [`Font::new`](crate::types::Font::new). A face goes by its typographic family (name id 16) and
/// its legacy one (id 1) when they differ, "Aptos" and "Aptos Display"; both are returned and
/// either finds it. From any thread; registered fonts stay until [`unregister`].
///
/// System fonts only promise letters and common punctuation. A symbol like `☷` or `≡`
/// falls back to whatever the device has, and may draw as a box or nothing on a phone, so
/// draw menu, grip and close marks with [`crate::vector::Icon`], or register a font holding
/// what the app needs.
///
/// ```
/// use aurea_render::text::fonts;
///
/// let bytes = std::fs::read("fonts/Tuffy.ttf").expect("Tuffy");
/// let families = fonts::register(bytes)?;
/// assert_eq!(families, ["Tuffy"]);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
///
/// # Errors
///
/// [`AureaError::InvalidFont`] when the bytes hold no font.
pub fn register(data: impl Into<Cow<'static, [u8]>>) -> AureaResult<Vec<String>> {
    add(&(Arc::new(data.into()) as FontBytes), None)
}

/// Takes out every registered face of `family`, one of the names [`register`] returned, and frees
/// its memory. Returns whether there were any. From any thread. Changes [`generation`]: text in the
/// family draws in what [`Font::new`](crate::types::Font::new) finds next, an installed font or a
/// fallback, and a [`FaceId`](crate::text::FaceId) of the family gives errors.
///
/// A file with other families too stays in memory until they go as well. So does one
/// [`face_data`](crate::face_data) gave out, until that is dropped, and one native widgets were set
/// to, for good.
///
/// ```
/// use aurea_render::text::fonts;
///
/// let bytes = std::fs::read("fonts/Tuffy.ttf").expect("Tuffy");
/// for family in fonts::register(bytes)? {
///     assert!(fonts::unregister(&family));
/// }
/// assert!(!fonts::unregister("Tuffy"));
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn unregister(family: &str) -> bool {
    let gone = REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&normalise(family));
    if gone.is_empty() {
        return false;
    }
    // before the faces go, so whoever misses one sees that the fonts changed
    GENERATION.fetch_add(1, Ordering::Relaxed);
    let keepers = KEEPERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for keeper in keepers.iter().filter_map(Weak::upgrade) {
        keeper.forget(&gone);
    }
    true
}

/// `make`, again when it fails while the fonts change: another thread may take out a font between
/// the shaping and the drawing of a run.
pub(crate) fn steady<T>(make: impl Fn() -> AureaResult<T>) -> AureaResult<T> {
    loop {
        let before = generation();
        let made = make();
        if made.is_ok() || generation() == before {
            return made;
        }
    }
}

/// The files of the registered faces called `family`.
pub(crate) fn registered(family: &str) -> Vec<FontBytes> {
    let want = normalise(family);
    let registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    let mut files: Vec<FontBytes> = Vec::new();
    for face in registry.faces.iter().filter(|f| f.info.is_named(&want)) {
        if !files.iter().any(|file| Arc::ptr_eq(file, &face.bytes)) {
            files.push(face.bytes.clone());
        }
    }
    files
}

fn add(bytes: &FontBytes, path: Option<&PathBuf>) -> AureaResult<Vec<String>> {
    let families = REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .add(bytes, path)?;
    GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(families)
}

/// Draws text that names no family, or a generic sans one, in the registered `family`. Changes
/// [`generation`].
///
/// ```
/// use aurea_render::text::fonts;
/// use aurea_render::{Font, face_data, shape_text};
///
/// let bytes = std::fs::read("fonts/Tuffy.ttf").expect("Tuffy");
/// fonts::register(bytes.clone())?;
/// fonts::set_default_family("Tuffy");
/// let font = Font::new("", 16.0);
/// let face = shape_text("A", &font)?.glyphs[0].face;
/// assert_eq!(face_data(face)?.bytes(), bytes.as_slice());
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn set_default_family(family: &str) {
    REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .default = Some(family.to_owned());
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Sets whether bold text in `family` may be made by widening its outlines, as it is by default
/// where the family has no bold face. Off, the regular face draws at bold weight, as a pixel font
/// wants. It holds for every [`Font`](crate::types::Font) of the family, widgets' and the theme's
/// included; [`Font::synthetic_bold`](crate::types::Font::synthetic_bold) does it
/// for one font. The name is matched as [`Font::new`](crate::types::Font::new) matches it. Changes
/// [`generation`].
///
/// ```
/// use aurea_render::text::fonts;
///
/// let before = fonts::generation();
/// fonts::set_synthetic_bold("My Pixel Font", false);
/// assert_ne!(fonts::generation(), before);
/// fonts::set_synthetic_bold("My Pixel Font", true);
/// ```
pub fn set_synthetic_bold(family: &str, allowed: bool) {
    let want = normalise(family);
    let mut registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    registry.plain_bold.retain(|name| *name != want);
    if !allowed {
        registry.plain_bold.push(want);
    }
    drop(registry);
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Whether bold text in `family` may be made by widening its outlines: true unless
/// [`set_synthetic_bold`] turned it off.
///
/// ```
/// use aurea_render::text::fonts;
///
/// assert!(fonts::allows_synthetic_bold("Some Family"));
/// ```
pub fn allows_synthetic_bold(family: &str) -> bool {
    !synthetic_bold_off(family)
}

/// Whether [`set_synthetic_bold`] turned bold synthesis off for `family`.
pub(crate) fn synthetic_bold_off(family: &str) -> bool {
    let registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    if registry.plain_bold.is_empty() {
        return false;
    }
    let family = match (is_default(family), &registry.default) {
        (true, Some(default)) => default.as_str(),
        _ => family,
    };
    let want = normalise(family);
    registry.plain_bold.contains(&want)
}

/// The family names registered so far, sorted and without repeats.
///
/// ```
/// use aurea_render::text::fonts;
///
/// fonts::register_file("fonts/Tuffy.ttf")?;
/// assert_eq!(fonts::families(), ["Tuffy"]);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn families() -> Vec<String> {
    let mut families: Vec<String> = REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .faces
        .iter()
        .flat_map(|f| [Some(&f.info.family), f.info.legacy.as_ref()])
        .flatten()
        .cloned()
        .collect();
    families.sort_unstable();
    families.dedup();
    families
}

/// The families installed on the system, sorted, for a font menu: the typographic family of each
/// face, so "Segoe UI" and not also "Segoe UI Semibold", on every platform. [`system_faces`] lists
/// the weights. Where the platform has no list of its own, the font folders are read once and
/// kept. Empty without the `system-fonts` feature.
///
/// ```
/// use aurea_render::text::fonts;
///
/// let families = fonts::system_families();
/// assert!(families.windows(2).all(|pair| pair[0] < pair[1]));
/// ```
pub fn system_families() -> Vec<String> {
    get_platform_rasterizer().system_families()
}

/// How a face slants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum FaceStyle {
    /// Upright.
    Normal,
    /// Drawn italic.
    Italic,
    /// A slanted upright.
    Oblique,
}

/// One installed face, from [`system_faces`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct InstalledFace {
    /// The family to show and to give [`Font::new`](crate::types::Font::new): the legacy name (id
    /// 1), so "Aptos Display" and "Segoe UI Semibold" are entries of their own, as in Office.
    /// The typographic name when the face has no legacy one.
    pub family: String,
    /// The typographic family (id 16), "Aptos" for "Aptos Display", to group faces under. Same
    /// as `family` when the face has no other.
    pub typographic_family: String,
    /// `family` in the user's UI language, for a font menu: the legacy name (id 1), else the
    /// typographic one (id 16), from the face's Windows record in that language, "함초롬바탕"
    /// for "HCR Batang". Same as `family` when the face has none in it. [`Font::new`] finds the
    /// face by this name as well.
    ///
    /// [`Font::new`]: crate::types::Font::new
    pub localized_family: String,
    /// The style in `typographic_family` (id 17), else in `family` (id 2): "Display Bold".
    pub subfamily: String,
    /// The weights it draws, 1 to 1000. One value for a static face (`OS/2` weight class); the
    /// `wght` axis range for a variable one.
    pub weight: RangeInclusive<f32>,
    /// The widths it draws as ratios of normal: 0.5 ultra condensed to 2.0 ultra expanded. One
    /// value for a static face (`OS/2` width class); the `wdth` axis range for a variable one.
    pub width: RangeInclusive<f32>,
    /// How it slants.
    pub style: FaceStyle,
}

/// The faces installed on the system, sorted by family, then weight, width and style, for a font
/// menu that shows weights and widths. The font folders are read once and kept, as for
/// [`system_families`], and a variable font is one face with its axis ranges. Faces whose family
/// starts with `.` are left out. Empty without the `system-fonts` feature.
///
/// ```
/// use aurea_render::text::fonts;
///
/// for face in fonts::system_faces() {
///     assert!(face.weight.start() <= face.weight.end());
/// }
/// ```
pub fn system_faces() -> Vec<InstalledFace> {
    Installed::shared().faces()
}

/// Counts changes to the registered fonts and default family. It moves when text may draw
/// differently, so a cache of measured text can key on it.
///
/// ```
/// use aurea_render::text::fonts;
///
/// let before = fonts::generation();
/// fonts::set_default_family("Sans");
/// assert_ne!(fonts::generation(), before);
/// ```
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed) as u64
}

pub(crate) fn get(id: u32) -> Option<Arc<Face>> {
    let registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    // ids only grow
    let at = registry.faces.binary_search_by_key(&id, |face| face.id);
    registry.faces.get(at.ok()?).cloned()
}

pub(crate) fn find(font: FontRef) -> Option<Arc<Face>> {
    let found = REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .find(font);
    #[cfg(feature = "std")]
    if found.is_none() && !is_default(font.family) && folder::load(&normalise(font.family)) {
        return REGISTRY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .find(font);
    }
    found
}

pub(crate) fn covering(font: FontRef, ch: char) -> Option<Arc<Face>> {
    REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .covering(font, ch)
}

/// As [`covering`], of the faces that keep color pictures.
pub(crate) fn covering_in_color(font: FontRef, ch: char) -> Option<Arc<Face>> {
    REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .covering_in_color(font, ch)
}

/// Taken shared by tests that count cache hits, and exclusively by one that registers.
#[cfg(test)]
pub(crate) static TEST_GUARD: RwLock<()> = RwLock::new(());

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::text::file_backend::FontFileRasterizer;
    use crate::text::glyph::FaceId;
    use crate::text::platform::PlatformTextRasterizer;
    use crate::types::{Font, FontWeight};

    const TUFFY: &[u8] = include_bytes!("../../fonts/Tuffy.ttf");

    fn tuffy() -> FontBytes {
        Arc::new(TUFFY)
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn a_menu_name_is_in_the_users_language_with_the_family_as_fallback() {
        let mut face = FaceInfo::synthetic("HCR Batang", "HCR Batang Regular", false, false);
        face.legacy_local = vec![(0x412, "함초롬바탕".to_owned())];
        face.typographic_local = vec![(0x411, "ハンチョロム".to_owned())];
        assert_eq!(face.describe_in(&[0x412]).localized_family, "함초롬바탕");
        assert_eq!(
            face.describe_in(&[0x409, 0x412]).localized_family,
            "HCR Batang"
        );
        assert_eq!(face.describe_in(&[]).localized_family, "HCR Batang");
        assert_eq!(face.describe_in(&[0x411]).localized_family, "ハンチョロム");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn a_qualifier_is_a_word_past_the_request_and_its_style() {
        assert!(qualified("osakamono", "osaka"));
        assert!(qualified("hoeflertextornaments", "hoeflertext"));
        assert!(!qualified("osaka", "osaka"));
        assert!(!qualified("osakabolditalicmt", "osaka"));
        assert!(!qualified("osakamono", "hoefler"));
    }

    /// A font file with only a `name` table of `(language, id, string)` records.
    #[cfg(feature = "system-fonts")]
    pub(crate) fn named(records: &[(u16, u16, &str)]) -> Vec<u8> {
        let count = u16::try_from(records.len()).expect("few");
        let mut table = Vec::new();
        for value in [0, count, 6 + 12 * count] {
            table.extend(value.to_be_bytes());
        }
        let mut strings = Vec::new();
        for &(language, id, text) in records {
            let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            for value in [3, 1, language, id] {
                table.extend(value.to_be_bytes());
            }
            for value in [utf16.len(), strings.len()] {
                table.extend(u16::try_from(value).expect("short").to_be_bytes());
            }
            strings.extend(utf16);
        }
        table.extend(strings);
        let mut font = Vec::new();
        font.extend(0x0001_0000u32.to_be_bytes());
        font.extend([0, 1, 0, 0, 0, 0, 0, 0]);
        font.extend(*b"name");
        font.extend(0u32.to_be_bytes());
        font.extend(28u32.to_be_bytes());
        font.extend(u32::try_from(table.len()).expect("short").to_be_bytes());
        font.extend(table);
        font
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn a_style_word_of_another_language_does_not_make_a_face_less_plain() {
        // Arial Bold is also "Arial Negrita"
        let bold = named(&[
            (0x409, FAMILY, "Report Sans"),
            (0x409, FULL, "Report Sans Bold"),
            (0x0C0A, FULL, "Report Sans Negrita"),
        ]);
        let bold = FaceInfo::read(&bold, 0).expect("a face");
        assert!(!bold.plainness("reportsans")[2]);
        let mono = named(&[
            (0x409, FAMILY, "Report Sans"),
            (0x409, FULL, "Report Sans Mono"),
        ]);
        let mono = FaceInfo::read(&mono, 0).expect("a face");
        assert!(mono.plainness("reportsans")[2]);
    }

    #[test]
    fn a_font_registered_later_stands_in_for_one_named_the_same() {
        let mut registry = Registry::default();
        registry.add(&tuffy(), None).expect("first");
        registry.add(&tuffy(), None).expect("second");
        let found = registry
            .find((&Font::new("Tuffy", 14.0)).into())
            .expect("Tuffy");
        assert_eq!(found.id, 1);
    }

    #[test]
    fn a_woff_font_registers_like_its_truetype() {
        let mut registry = Registry::default();
        let woff: FontBytes = Arc::new(include_bytes!("../../fonts/Tuffy.woff").as_slice());
        assert_eq!(
            registry.add(&woff, None).expect("WOFF registers"),
            ["Tuffy"]
        );
        let face = registry
            .find((&Font::new("Tuffy", 14.0)).into())
            .expect("Tuffy");
        assert!(face.data.has_char('A'));
    }

    #[test]
    fn rejects_what_is_not_a_font() {
        let mut registry = Registry::default();
        assert!(matches!(
            registry.add(&(Arc::new(b"nope".as_slice()) as FontBytes), None),
            Err(AureaError::InvalidFont)
        ));
        assert!(registry.faces.is_empty());
    }

    #[test]
    fn finds_by_family_ignoring_case_and_spaces() {
        let mut registry = Registry::default();
        let families = registry.add(&tuffy(), None).expect("a font");
        assert_eq!(families, ["Tuffy"]);
        let find = |name: &str| registry.find((&Font::new(name, 14.0)).into()).is_some();
        assert!(find("tuffy") && find(" T U F F Y "));
        assert!(registry.faces[0].info.names.len() >= 2, "full names too");
        assert!(!find("Tuf") && !find(""));
    }

    #[test]
    fn the_default_family_takes_generic_names_only() {
        let mut registry = Registry::default();
        registry.add(&tuffy(), None).expect("a font");
        registry.default = Some("Tuffy".to_owned());
        let find = |name: &str| registry.find((&Font::new(name, 14.0)).into()).is_some();
        assert!(find("") && find("Sans") && find("system-ui"));
        assert!(!find("serif") && !find("Consolas"));
    }

    #[test]
    fn covering_finds_only_a_face_with_the_glyph() {
        let mut registry = Registry::default();
        registry.add(&tuffy(), None).expect("a font");
        let font = Font::new("", 14.0);
        assert!(registry.covering((&font).into(), 'A').is_some());
        assert!(registry.covering((&font).into(), '가').is_none());
    }

    /// Tuffy as `name` with U+1F600 alone, its A in one color layer.
    fn color_font(name: &[u8; 5]) -> Vec<u8> {
        let mut font = TUFFY.to_vec();
        let mut replace = |old: &[u8; 4], new: &[u8; 4], table: &[u8]| {
            let (tags, _) = font.as_chunks::<4>();
            let at = tags.iter().position(|tag| tag == old).expect("table") * 4;
            font.resize(font.len().next_multiple_of(4), 0);
            let start = u32::try_from(font.len()).expect("small");
            let len = u32::try_from(table.len()).expect("small");
            font[at..at + 4].copy_from_slice(new);
            font[at + 8..at + 12].copy_from_slice(&start.to_be_bytes());
            font[at + 12..at + 16].copy_from_slice(&len.to_be_bytes());
            font.extend(table);
        };
        // one full Unicode subtable, in format 12, with one group
        let cmap: [u32; 10] = [1, 0x0003_000A, 12, 12 << 16, 28, 0, 1, 0x1F600, 0x1F600, 36];
        replace(b"cmap", b"cmap", &cmap.map(u32::to_be_bytes).concat());
        let colr: [u16; 12] = [0, 1, 0, 14, 0, 20, 1, 36, 0, 1, 36, 0];
        replace(b"prop", b"COLR", &colr.map(u16::to_be_bytes).concat());
        // one family name, for Windows in English
        let mut names: Vec<u8> = [0u16, 1, 18, 3, 1, 0x409, 1, 10, 0]
            .map(u16::to_be_bytes)
            .concat();
        names.extend(name.iter().flat_map(|&letter| [0, letter]));
        replace(b"name", b"name", &names);
        font
    }

    #[test]
    fn a_registered_color_font_comes_before_the_systems() {
        let _only_one = TEST_GUARD.write();
        let bytes = color_font(b"Smile");
        assert_eq!(register(bytes.clone()).expect("a font"), ["Smile"]);
        let raster = get_platform_rasterizer();
        for (family, ch) in [("", '😀'), ("Tuffy", '😀'), ("Smile", '😀')] {
            let font = Font::new(family, 24.0);
            let primary = raster.face((&font).into()).expect("a face");
            for face in [
                raster.face_for_char((&font).into(), primary, ch),
                raster.face_for_emoji((&font).into(), primary, ch),
            ] {
                let data = raster.face_data(face).expect("data");
                assert!(data.bytes() == bytes, "in {family:?}");
            }
        }
        assert!(unregister("Smile"));
    }

    /// The face `raster` drew 😀 of `font` in.
    fn drawn_in(raster: &dyn PlatformTextRasterizer, font: &Font) -> FaceId {
        let face = raster.face(font.into()).expect("a face");
        let glyph = raster.face_data(face).expect("data").glyph_index('😀');
        let drawn = raster.rasterize_subpixel(face, glyph, 24.0);
        assert!(drawn.is_ok());
        face
    }

    #[test]
    fn a_font_taken_out_is_freed_and_no_longer_found() {
        let _only_one = TEST_GUARD.write();
        let bytes: FontBytes = Arc::new(color_font(b"Going"));
        let held = Arc::downgrade(&bytes);
        assert_eq!(add(&bytes, None).expect("a font"), ["Going"]);
        drop(bytes);
        let font = Font::new("Going", 24.0);
        let bold = font.clone().weight(FontWeight::Bold);
        let backends: [Box<dyn PlatformTextRasterizer>; 2] = [
            get_platform_rasterizer(),
            Box::new(FontFileRasterizer::new()),
        ];
        let faces = backends
            .each_ref()
            .map(|raster| [&font, &bold].map(|font| drawn_in(raster.as_ref(), font)));
        assert!(held.upgrade().is_some());

        let before = generation();
        assert!(unregister(" going"));
        assert_ne!(generation(), before);
        assert!(held.upgrade().is_none(), "something still holds the font");
        for (raster, faces) in backends.iter().zip(faces) {
            assert!(faces.iter().all(|&face| raster.face_data(face).is_err()));
            let next = raster.face((&font).into()).expect("a fallback");
            assert!(!faces.contains(&next) && raster.face_data(next).is_ok());
        }
    }

    #[test]
    fn taking_a_family_out_leaves_the_ids_of_the_others() {
        let mut registry = Registry::default();
        let smile: FontBytes = Arc::new(color_font(b"Smile"));
        registry.add(&smile, None).expect("first");
        registry.add(&tuffy(), None).expect("second");
        assert_eq!(registry.remove("smile"), [0]);
        registry.add(&smile, None).expect("third");
        let ids: Vec<u32> = registry.faces.iter().map(|face| face.id).collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn turned_text_has_no_outline_under_a_layered_glyph() {
        use crate::recording::RecordingContext;
        use crate::renderer::DrawingContext;
        use crate::scene::command::DrawCommand;
        use crate::scene::display_list::DisplayList;
        use crate::types::{Paint, Point};

        let _only_one = TEST_GUARD.write();
        // 😀 is one color layer; the plain outline of its glyph is there too
        register(color_font(b"Smile")).expect("a font");
        let (outlines, pictures) = {
            let mut list = DisplayList::new();
            let mut ctx = RecordingContext::new(&mut list, 100, 100);
            ctx.rotate(0.5).expect("rotate");
            let font = Font::new("Smile", 24.0);
            ctx.draw_text_with_font("😀", Point::new(40.0, 40.0), &font, &Paint::default())
                .expect("text");
            drop(ctx);
            let count = |of: fn(&DrawCommand) -> bool| {
                list.items().iter().filter(|item| of(&item.command)).count()
            };
            (
                count(|c| matches!(c, DrawCommand::DrawPath(p, _) if !p.commands.is_empty())),
                count(|c| matches!(c, DrawCommand::DrawImageQuad(..))),
            )
        };
        assert!(unregister("Smile"));
        assert_eq!((outlines, pictures), (0, 1));
    }

    #[test]
    fn closest_face_wins_on_style_then_width_then_weight() {
        let mut registry = Registry::default();
        registry.add(&tuffy(), None).expect("a font");
        let mut bold = Face::read(1, &registry.faces[0].bytes, 0).expect("face");
        bold.info.weight = 700.0;
        let mut italic = Face::read(2, &registry.faces[0].bytes, 0).expect("face");
        italic.info.italic = true;
        let mut condensed = Face::read(3, &registry.faces[0].bytes, 0).expect("face");
        condensed.info.weight = 700.0;
        condensed.info.width = 0.75;
        registry.faces.push(Arc::new(condensed));
        registry.faces.push(Arc::new(bold));
        registry.faces.push(Arc::new(italic));
        let pick = |font: Font| registry.find((&font).into()).expect("a face").id;
        let tuffy = Font::new("Tuffy", 14.0);
        assert_eq!(pick(tuffy.clone()), 0);
        assert_eq!(pick(tuffy.clone().weight(FontWeight::Bold)), 1);
        assert_eq!(pick(tuffy.style(FontStyle::Italic)), 2);
    }

    #[test]
    fn a_weight_axis_takes_the_weight_unless_one_was_picked() {
        let registry = {
            let mut r = Registry::default();
            r.add(&tuffy(), None).expect("a font");
            r
        };
        let mut face = Face::read(0, &registry.faces[0].bytes, 0).expect("face");
        face.info.weights = Some((100.0, 800.0));
        let bold = Font::new("Tuffy", 14.0).weight(FontWeight::Number(900));
        assert_eq!(face.info.variations((&bold).into())[0].value, 800.0);
        assert_eq!(face.info.distance((&bold).into()), 100.0);
        let picked = bold.variation("wght", 300.0);
        let variations = face.info.variations((&picked).into());
        assert_eq!(variations.len(), 1);
        assert_eq!(variations[0].value, 300.0);
    }

    /// A font of only a name table, an `OS/2` table of `weight` and an `fvar` table of `axes`
    /// as `(tag, min, max)`. `names` are `(id, string)`.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn sfnt(
        names: &[(u16, &str)],
        weight: u16,
        axes: &[([u8; 4], i32, i32)],
    ) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut name = vec![0, 0, 0, names.len() as u8];
        name.extend_from_slice(&u16::try_from(6 + names.len() * 12).unwrap().to_be_bytes());
        for &(id, text) in names {
            let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            for field in [3, 1, 0x409, id, utf16.len() as u16, strings.len() as u16] {
                name.extend_from_slice(&field.to_be_bytes());
            }
            strings.extend(utf16);
        }
        name.extend(strings);
        let mut os2 = vec![0; 78];
        os2[4..6].copy_from_slice(&weight.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        let mut tables = vec![(*b"OS/2", os2), (*b"name", name)];
        if !axes.is_empty() {
            let mut fvar = vec![
                0,
                1,
                0,
                0,
                0,
                16,
                0,
                0,
                0,
                axes.len() as u8,
                0,
                20,
                0,
                0,
                0,
                0,
            ];
            for &(tag, min, max) in axes {
                fvar.extend_from_slice(&tag);
                for value in [min, 400 << 16, max] {
                    fvar.extend_from_slice(&value.to_be_bytes());
                }
                fvar.extend_from_slice(&[0; 4]);
            }
            tables.push((*b"fvar", fvar));
        }
        let mut font = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
        let mut at = 12 + tables.len() * 16;
        for (tag, data) in &tables {
            font.extend_from_slice(tag);
            font.extend_from_slice(&[0; 4]);
            font.extend_from_slice(&(at as u32).to_be_bytes());
            font.extend_from_slice(&(data.len() as u32).to_be_bytes());
            at += data.len();
        }
        font.extend(tables.into_iter().flat_map(|(_, data)| data));
        font
    }

    /// A Tuffy face standing as the font `bytes`, with a style for the weight pick.
    fn face_as(id: u32, bytes: &[u8]) -> Arc<Face> {
        let mut face = Face::read(id, &tuffy(), 0).expect("face");
        face.info = FaceInfo::read(bytes, 0).expect("names");
        Arc::new(face)
    }

    #[test]
    fn a_face_is_found_by_its_legacy_and_its_typographic_family() {
        let plain = sfnt(&[(1, "Aptos"), (2, "Regular")], 400, &[]);
        let display = sfnt(
            &[
                (1, "Aptos Display"),
                (2, "Regular"),
                (16, "Aptos"),
                (17, "Display"),
            ],
            400,
            &[],
        );
        let semibold = sfnt(
            &[
                (1, "Aptos SemiBold"),
                (2, "Regular"),
                (16, "Aptos"),
                (17, "SemiBold"),
            ],
            600,
            &[],
        );
        let info = FaceInfo::read(&display, 0).expect("names");
        assert_eq!(
            (info.family.as_str(), info.legacy.as_deref()),
            ("Aptos", Some("Aptos Display"))
        );

        // The display face last, which would win a tie.
        let registry = Registry {
            faces: vec![
                face_as(0, &plain),
                face_as(1, &semibold),
                face_as(2, &display),
            ],
            ..Registry::default()
        };
        let pick = |name: &str, weight: u16| {
            let font = Font::new(name, 14.0).weight(FontWeight::Number(weight));
            registry.find((&font).into()).map(|face| face.id)
        };
        assert_eq!(pick("Aptos Display", 400), Some(2));
        assert_eq!(pick("aptos display", 700), Some(2));
        assert_eq!(pick("Aptos", 400), Some(0), "not the Display face");
        assert_eq!(
            pick("Aptos", 600),
            Some(1),
            "SemiBold is Aptos, not a variant"
        );
        assert_eq!(pick("Aptos SemiBold", 400), Some(1));
        assert_eq!(pick("Aptos Narrow", 400), None);
    }

    #[test]
    fn a_face_inside_a_legacy_family_is_picked_by_its_subfamily() {
        let at = |style: &str, weight| {
            sfnt(
                &[(1, "X Display"), (2, style), (16, "X"), (17, "Display")],
                weight,
                &[],
            )
        };
        let registry = Registry {
            faces: vec![
                face_as(0, &at("Regular", 400)),
                face_as(1, &at("Bold", 700)),
            ],
            ..Registry::default()
        };
        let bold = Font::new("X Display", 14.0).weight(FontWeight::Bold);
        assert_eq!(registry.find((&bold).into()).map(|f| f.id), Some(1));
        let regular = Font::new("X", 14.0);
        assert_eq!(registry.find((&regular).into()).map(|f| f.id), Some(0));
        assert_eq!(registry.faces[1].info.subfamily, "Display");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn an_installed_faces_ranges_come_from_os2_or_fvar() {
        let fixed = sfnt(&[(1, "Fixed Bold"), (16, "Fixed")], 700, &[]);
        let fixed = FaceInfo::read(&fixed, 0).expect("names").describe_in(&[]);
        assert_eq!(fixed.family, "Fixed Bold");
        assert_eq!(fixed.typographic_family, "Fixed");
        assert_eq!((fixed.weight, fixed.width), (700.0..=700.0, 1.0..=1.0));

        let axes = [(WGHT, 100 << 16, 900 << 16), (WDTH, 75 << 16, 125 << 16)];
        let variable = sfnt(&[(1, "Var")], 400, &axes);
        let variable = FaceInfo::read(&variable, 0)
            .expect("names")
            .describe_in(&[]);
        assert_eq!(variable.weight, 100.0..=900.0);
        assert_eq!(variable.width, 0.75..=1.25);
        assert_eq!(variable.style, FaceStyle::Normal);
    }

    // The registry is global, so everything that goes through it is here.
    #[test]
    fn a_registered_font_draws_on_the_platform_backend() {
        let _only_one = TEST_GUARD.write();
        let name = "Tuffy";
        let raster = get_platform_rasterizer();
        let font = Font::new(name, 24.0);
        let before = generation();
        let fallback = raster.face((&font).into()).expect("a face");
        assert_eq!(register(TUFFY).expect("a font"), [name]);
        assert_ne!(generation(), before);
        assert!(families().contains(&name.to_owned()));

        let face = raster.face((&font).into()).expect("the registered face");
        assert_ne!(face, fallback, "registering takes over a resolved name");
        let data = raster.face_data(face).expect("data");
        assert_eq!(data.bytes(), TUFFY);
        let glyph = data.glyph_index('H');
        let drawn = raster.rasterize_subpixel(face, glyph, 24.0).expect("glyph");
        assert!(drawn.coverage.iter().any(|&c| c > 200));
        let (ascent, descent) = raster.face_metrics(face, 24.0);
        assert!(ascent > 0.0 && descent > 0.0);
        let bold = font.clone().weight(FontWeight::Bold);
        assert_eq!(
            raster.face_for_char((&bold).into(), face, 'H'),
            face,
            "the face has it"
        );
    }

    #[test]
    #[ignore = "changes the font of every test measuring beside it; run with --ignored"]
    fn the_default_family_takes_over_the_unnamed_font() {
        let _only_one = TEST_GUARD.write();
        let name = "Tuffy";
        assert_eq!(register(TUFFY).expect("a font"), [name]);
        set_default_family(name);
        let raster = get_platform_rasterizer();
        let plain = Font::new("", 24.0);
        let default = raster.face((&plain).into()).expect("the default");
        let bytes = raster.face_data(default).expect("data").bytes().to_vec();
        REGISTRY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .default = None;
        GENERATION.fetch_add(1, Ordering::Relaxed);
        assert_eq!(bytes, TUFFY);
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn the_system_lists_its_families() {
        let families = system_families();
        assert!(families.windows(2).all(|pair| pair[0] < pair[1]));
        #[cfg(windows)]
        assert!(families.iter().any(|family| family == "Segoe UI"));
    }
}
