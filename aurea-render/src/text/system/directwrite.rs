//! DirectWrite glyph rasterizer (Windows): hinted ClearType subpixel coverage.

use super::dwrite::{FontCollection, FontFace, FontFile};
use crate::text::file_backend::outline_subpixel;
use crate::text::fonts::Keeper;
use crate::text::glyph::{FaceData, FaceId, FontBytes, GlyphKey, Synthetic, Want};
use crate::text::platform::{FontRef, PlatformTextRasterizer, SubpixelGlyph};
use crate::text::system::{Installed, WeakBytes, file_bytes};
use crate::text::{CacheKind, GLYPH_BYTES, GLYPH_CAP, LruCache, budget, shared};
use crate::text::{color, fonts};
use crate::types::{FontStyle, FontVariation, FontWeight};
use aurea_foundation::sync::PoisonError;
use aurea_foundation::{AureaError, AureaResult, FastHasher};
use littra::emoji::presentation;
use std::collections::HashMap;
use std::iter::once;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FaceKey {
    family_hash: u64,
    weight: FontWeight,
    style: FontStyle,
    variations: u64,
    synthetic_bold: bool,
}

impl FaceKey {
    fn from_font(font: FontRef) -> Self {
        use std::hash::{Hash, Hasher};

        let mut hasher = FastHasher::default();
        font.family.hash(&mut hasher);
        Self {
            family_hash: hasher.finish(),
            weight: font.weight,
            style: font.style,
            variations: font.variation_hash(),
            synthetic_bold: font.synthetic_bold,
        }
    }
}

struct FaceEntry {
    face: FontFace,
    ascent: f32,
    descent: f32,
    units_per_em: f32,
    variations: Vec<FontVariation>,
    data: OnceLock<Option<Arc<FaceData>>>,
    /// Set for a registered font, which has no file DirectWrite could read back.
    registered: Option<FontBytes>,
    /// What the request asked of the face, to find what it lacks.
    want: Want,
    /// The file a registered font was read from, when it was read from one.
    registered_file: Option<(PathBuf, u32)>,
}

const FALLBACK_FAMILIES: &[&str] = &[
    "Segoe UI",
    "Malgun Gothic",
    "Microsoft YaHei",
    "Yu Gothic UI",
    "Microsoft JhengHei",
    "Nirmala UI",
    "Leelawadee UI",
    "Ebrima",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Segoe UI Historic",
];

/// Where an emoji is drawn: in colour, with its sequences joined.
const EMOJI_FAMILY: &str = "Segoe UI Emoji";

/// Kana take Japanese UI forms; Malgun Gothic, earlier in the list, has kana too.
fn first_choice(ch: char) -> Option<&'static str> {
    matches!(ch, '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF65}'..='\u{FF9F}')
        .then_some("Yu Gothic UI")
}

/// Entries kept in the char-to-face cache before it starts over.
const CHAR_FACE_CAP: usize = 4096;

/// What a face is built from: the registered face, or `None` for the system's, and the request.
type Source = (Option<u32>, FaceKey, Want);

/// The faces built so far.
#[derive(Default)]
struct Faces {
    /// By id. `None` once the registered font it was built from is taken out.
    entries: Vec<Option<Arc<FaceEntry>>>,
    known: HashMap<Source, FaceId>,
    /// The face of each request at `generation`.
    by_key: HashMap<FaceKey, FaceId>,
    generation: u64,
}

impl Faces {
    /// The id of `key` at `generation`. Drops what was found at any other.
    fn at(&mut self, key: &FaceKey, generation: u64) -> Option<FaceId> {
        if self.generation != generation {
            self.by_key.clear();
            self.generation = generation;
        }
        self.by_key.get(key).copied()
    }
}

impl Keeper for Mutex<Faces> {
    fn forget(&self, gone: &[u32]) {
        let mut faces = self.lock().unwrap_or_else(PoisonError::into_inner);
        let Faces { entries, known, .. } = &mut *faces;
        known.retain(|(registered, ..), face| {
            let keep = registered.is_none_or(|id| !gone.contains(&id));
            if !keep && let Some(entry) = entries.get_mut(face.0 as usize) {
                *entry = None;
            }
            keep
        });
    }
}

pub struct DirectWriteRasterizer {
    collection: FontCollection,
    faces: Arc<Mutex<Faces>>,
    glyphs: Arc<Mutex<LruCache<GlyphKey, Arc<SubpixelGlyph>>>>,
    /// Chosen face per (primary face, char, generation). A primary face already fixes the weight,
    /// style and variations the fallbacks are resolved with, so the pair fully determines the
    /// answer.
    char_faces: Mutex<HashMap<(FaceId, char, u64), FaceId>>,
    /// Font file bytes by path, shared by every face read from that file.
    file_bytes: Mutex<HashMap<PathBuf, WeakBytes>>,
}

impl DirectWriteRasterizer {
    pub fn new() -> AureaResult<Self> {
        let faces = Arc::default();
        fonts::watch(&faces);
        Ok(Self {
            collection: FontCollection::system().ok_or(AureaError::RenderingFailed)?,
            faces,
            glyphs: shared(
                CacheKind::Glyph,
                LruCache::with_budget(GLYPH_CAP, budget(CacheKind::Glyph, GLYPH_BYTES)),
            ),
            char_faces: Mutex::new(HashMap::new()),
            file_bytes: Mutex::new(HashMap::new()),
        })
    }

    fn shared_bytes(&self, file: &FontFile) -> Option<FontBytes> {
        let view = |file: &FontFile| file.view().map(|view| -> FontBytes { Arc::new(view) });
        let Some(path) = file.path() else {
            return view(file);
        };
        let mut cache = self
            .file_bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(bytes) = cache.get(&path).and_then(Weak::upgrade) {
            return Some(bytes);
        }
        let bytes = view(file)?;
        cache.retain(|_, weak| weak.strong_count() > 0);
        cache.insert(path, Arc::downgrade(&bytes));
        Some(bytes)
    }

    fn get(&self, face: FaceId) -> AureaResult<Arc<FaceEntry>> {
        self.faces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .get(face.0 as usize)
            .cloned()
            .flatten()
            .ok_or(AureaError::RenderingFailed)
    }

    fn resolve(&self, font: FontRef) -> AureaResult<FaceEntry> {
        let names = candidates(font.family);
        if names[0] == font.family
            && !font.family.is_empty()
            && self.collection.family_by_name(font.family).is_none()
        {
            // DirectWrite groups by typographic family and does not know "Segoe UI Semibold";
            // the installed faces go by it, as `fonts::system_faces` lists them.
            if let Some(entry) = self.installed(font) {
                return Ok(entry);
            }
        }
        let family = names
            .into_iter()
            .filter(|name| !name.is_empty())
            .find_map(|name| self.collection.family_by_name(name))
            .ok_or(AureaError::RenderingFailed)?;
        let face = family
            .matching_face(font.weight.number(), font.style == FontStyle::Italic)
            .ok_or(AureaError::RenderingFailed)?;
        Ok(entry(face, font.variations.to_vec(), None, Want::of(font)))
    }

    /// The face of an installed file that goes by `font`'s family name, which logs when none does.
    fn installed(&self, font: FontRef) -> Option<FaceEntry> {
        let located = Installed::shared().find(font)?;
        let bytes = file_bytes(&located.path)?;
        let native = FontFace::from_bytes(bytes.clone(), located.index)?;
        let mut entry = entry(native, located.variations, Some(bytes), Want::of(font));
        entry.registered_file = Some((located.path, located.index));
        Some(entry)
    }

    /// The registered `face` as `font` asks for it, unless DirectWrite does not take it.
    fn registered(&self, face: &fonts::Face, key: FaceKey, font: FontRef) -> Option<FaceId> {
        let want = Want::of(font);
        let build = || {
            let native = FontFace::from_bytes(face.bytes.clone(), face.index)
                .ok_or(AureaError::InvalidFont)?;
            let bytes = Some(face.bytes.clone());
            let mut entry = entry(native, face.info.variations(font), bytes, want);
            entry.registered_file = face.path.clone().map(|path| (path, face.index));
            Ok(entry)
        };
        self.built((Some(face.id), key, want), build).ok()
    }

    /// The face of `source`, from `build` when it is new.
    fn built(
        &self,
        source: Source,
        build: impl FnOnce() -> AureaResult<FaceEntry>,
    ) -> AureaResult<FaceId> {
        let lock = || self.faces.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&id) = lock().known.get(&source) {
            return Ok(id);
        }
        let entry = build()?;
        let mut faces = lock();
        if let Some(&id) = faces.known.get(&source) {
            return Ok(id);
        }
        // asked under the lock `forget` takes, so a font taken out meanwhile does not come back in
        if source.0.is_some_and(|id| fonts::get(id).is_none()) {
            return Err(AureaError::RenderingFailed);
        }
        let id = u32::try_from(faces.entries.len()).map_err(|_| AureaError::RenderingFailed)?;
        faces.entries.push(Some(Arc::new(entry)));
        faces.known.insert(source, FaceId(id));
        Ok(FaceId(id))
    }

    fn has_glyph(&self, face: FaceId, ch: char) -> bool {
        self.get(face)
            .is_ok_and(|entry| entry.face.glyph_index(ch).is_some())
    }
}

fn entry(
    face: FontFace,
    variations: Vec<FontVariation>,
    registered: Option<FontBytes>,
    want: Want,
) -> FaceEntry {
    let face = if variations.is_empty() {
        face
    } else {
        face.varied(&variations).unwrap_or(face)
    };
    let (ascent, descent, units_per_em) = face.metrics();
    FaceEntry {
        face,
        ascent,
        descent,
        units_per_em,
        variations,
        data: OnceLock::new(),
        registered,
        want,
        registered_file: None,
    }
}

impl DirectWriteRasterizer {
    /// `primary` when it has `ch`, else the first registered or fallback face that does.
    fn face_with_glyph(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        let key = (primary, ch, fonts::generation());
        if let Some(&face) = self
            .char_faces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return face;
        }
        let face = if self.has_glyph(primary, ch) {
            primary
        } else {
            let registered = fonts::covering(font, ch).map(|f| f.info.family.clone());
            registered
                .iter()
                .map(String::as_str)
                .chain(first_choice(ch))
                .chain(FALLBACK_FAMILIES.iter().copied())
                .filter_map(|family| self.face(FontRef { family, ..font }).ok())
                .filter(|&face| face != primary)
                .find(|&face| self.has_glyph(face, ch))
                .unwrap_or(primary)
        };
        let mut cache = self
            .char_faces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if cache.len() >= CHAR_FACE_CAP {
            cache.clear();
        }
        cache.insert(key, face);
        face
    }
}

impl PlatformTextRasterizer for DirectWriteRasterizer {
    fn draws_in_color(&self, face: FaceId) -> bool {
        self.face_data(face).is_ok_and(|data| color::colored(&data))
    }

    fn face(&self, font: FontRef) -> AureaResult<FaceId> {
        let key = FaceKey::from_font(font);
        let generation = fonts::generation();
        let lock = || self.faces.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = lock().at(&key, generation) {
            return Ok(id);
        }
        let registered = fonts::find(font);
        let id = match registered.and_then(|face| self.registered(&face, key, font)) {
            Some(id) => id,
            None => self.built((None, key, Want::of(font)), || self.resolve(font))?,
        };
        let mut faces = lock();
        if faces.at(&key, generation).is_none() {
            faces.by_key.insert(key, id);
        }
        Ok(id)
    }

    fn face_for_emoji(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        if self.has_glyph(primary, ch) && self.draws_in_color(primary) {
            return primary;
        }
        // registered fonts come before the system's
        let registered = fonts::covering_in_color(font, ch);
        let family = registered
            .as_ref()
            .map_or(EMOJI_FAMILY, |face| face.info.family.as_str());
        self.face(FontRef { family, ..font })
            .ok()
            .filter(|&face| self.has_glyph(face, ch))
            .unwrap_or_else(|| self.face_with_glyph(font, primary, ch))
    }

    fn face_for_text(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        let face = self.face_for_char(font, primary, ch);
        if !self.draws_in_color(face) {
            return face;
        }
        // Segoe UI Symbol, one of the fallbacks, has most emoji without color
        let fallbacks = FALLBACK_FAMILIES
            .iter()
            .filter_map(|family| self.face(FontRef { family, ..font }).ok());
        once(self.face_with_glyph(font, primary, ch))
            .chain(fallbacks)
            .find(|&face| self.has_glyph(face, ch) && !self.draws_in_color(face))
            .unwrap_or(face)
    }

    fn face_for_char(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        if ch.is_whitespace() || ch.is_control() {
            return primary;
        }
        if presentation(ch) && !self.draws_in_color(primary) {
            return self.face_for_emoji(font, primary, ch);
        }
        self.face_with_glyph(font, primary, ch)
    }

    fn face_file(&self, face: FaceId) -> Option<(PathBuf, u32)> {
        let entry = self.get(face).ok()?;
        if entry.registered.is_some() {
            return entry.registered_file.clone();
        }
        Some((entry.face.file()?.path()?, entry.face.index()))
    }

    fn face_data(&self, face: FaceId) -> AureaResult<Arc<FaceData>> {
        let entry = self.get(face)?;
        entry
            .data
            .get_or_init(|| {
                let bytes = match &entry.registered {
                    Some(bytes) => bytes.clone(),
                    None => {
                        let file = entry.face.file()?;
                        self.shared_bytes(&file)?
                    }
                };
                FaceData::new(bytes, entry.face.index(), &entry.variations).map(|data| {
                    // a picture font keeps its pictures as they are
                    let synthetic = if color::colored(&data) {
                        Synthetic::NONE
                    } else {
                        data.synthetic_for(entry.want)
                    };
                    Arc::new(data.with_synthetic(synthetic))
                })
            })
            .clone()
            .ok_or(AureaError::RenderingFailed)
    }

    fn system_families(&self) -> Vec<String> {
        self.collection.family_names()
    }

    fn face_metrics(&self, face: FaceId, size: f32) -> (f32, f32) {
        self.get(face).map_or((size * 0.8, size * 0.2), |e| {
            let scale = size / e.units_per_em;
            (e.ascent * scale, e.descent * scale)
        })
    }

    fn rasterize_subpixel(
        &self,
        face: FaceId,
        glyph: u16,
        size: f32,
    ) -> AureaResult<Arc<SubpixelGlyph>> {
        let key = GlyphKey::new(face, glyph, size);
        if let Some(cached) = self
            .glyphs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned()
        {
            return Ok(cached);
        }
        // a made-bold or slanted face is drawn from its altered outlines, which DirectWrite's
        // hinted bitmaps cannot follow
        let glyph = match self.face_data(face) {
            Ok(data) if !data.synthetic().is_none() => outline_subpixel(&data, glyph, size),
            _ => self
                .get(face)?
                .face
                .subpixel_glyph(glyph, size)
                .ok_or(AureaError::RenderingFailed)?,
        };
        let bytes = glyph.coverage.len();
        let glyph = Arc::new(glyph);
        self.glyphs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert_sized(key, glyph.clone(), bytes);
        Ok(glyph)
    }
}

fn candidates(family: &str) -> [&str; 4] {
    match family.to_ascii_lowercase().as_str() {
        "" | "sans" | "sans-serif" | "system-ui" | "ui-sans-serif" => {
            ["Segoe UI Variable Text", "Segoe UI", "Arial", "Consolas"]
        }
        "serif" | "ui-serif" => ["Cambria", "Times New Roman", "Segoe UI", "Consolas"],
        "mono" | "monospace" | "ui-monospace" => {
            ["Cascadia Mono", "Consolas", "Courier New", "Segoe UI"]
        }
        _ => [family, "Segoe UI", "Consolas", "Cascadia Mono"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Font;

    #[test]
    fn numeric_face_selection_distinguishes_light_regular_and_semibold() {
        let raster = DirectWriteRasterizer::new().expect("directwrite");
        let font = Font::new("Segoe UI", 18.0);
        let light = font.clone().weight(FontWeight::from_number(300));
        let semibold = font.clone().weight(FontWeight::from_number(600));
        let regular_face = raster.face((&font).into()).expect("regular");
        let light_face = raster.face((&light).into()).expect("light");
        let semibold_face = raster.face((&semibold).into()).expect("semibold");
        let data = |face| raster.face_data(face).expect("face bytes");
        let weight = |face| {
            let data = data(face);
            use skrifa::raw::TableProvider;
            let parsed = skrifa::FontRef::from_index(data.bytes(), data.index()).expect("font");
            parsed.os2().expect("weight table").us_weight_class()
        };
        assert!(weight(light_face) < weight(regular_face));
        assert!(weight(semibold_face) > weight(regular_face));
    }

    #[test]
    fn every_listed_family_and_localized_name_is_found() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        let missing: Vec<String> = fonts::system_faces()
            .into_iter()
            .flat_map(|face| [face.family, face.localized_family])
            .filter(|name| {
                r.collection.family_by_name(name).is_none()
                    && r.installed(FontRef::from(&Font::new(name, 16.0))).is_none()
            })
            .collect();
        assert!(missing.is_empty(), "not found: {missing:?}");
    }

    #[test]
    fn a_legacy_family_draws_its_own_face() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        if r.collection.family_by_name("Segoe UI Semibold").is_some()
            || !fonts::system_faces()
                .iter()
                .any(|face| face.family == "Segoe UI Semibold")
        {
            return;
        }
        let plain = r
            .face((&Font::new("Segoe UI", 16.0)).into())
            .expect("plain");
        let semi = r
            .face((&Font::new("Segoe UI Semibold", 16.0)).into())
            .expect("semibold");
        assert_ne!(r.face_file(plain), r.face_file(semi));
    }

    #[test]
    fn faces_of_one_collection_file_share_bytes() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        // Cambria and Cambria Math are two faces of cambria.ttc.
        if r.collection.family_by_name("Cambria Math").is_none() {
            return;
        }
        let text = Font::new("Cambria", 14.0);
        let math = Font::new("Cambria Math", 14.0);
        let a = r.face((&text).into()).expect("cambria");
        let b = r.face((&math).into()).expect("cambria math");
        assert_ne!(a, b);
        let da = r.face_data(a).expect("bytes");
        let db = r.face_data(b).expect("bytes");
        assert_eq!(da.bytes().as_ptr(), db.bytes().as_ptr());
    }

    #[test]
    fn hangul_in_segoe_ui_comes_from_a_fallback() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        let font = Font::new("Segoe UI", 14.0);
        let font: FontRef = (&font).into();
        let primary = r.face(font).expect("segoe ui");
        let face = r.face_for_char(font, primary, '가');
        assert_ne!(face, primary);
        assert!(r.has_glyph(face, '가'));
    }

    #[test]
    fn an_emoji_asked_for_as_text_comes_without_color() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        // the second has them in color itself
        for family in ["Segoe UI", EMOJI_FAMILY] {
            let font = Font::new(family, 14.0);
            let font: FontRef = (&font).into();
            let primary = r.face(font).expect("face");
            for ch in ['☔', '⚡', '⌚'] {
                assert!(r.draws_in_color(r.face_for_char(font, primary, ch)));
                let text = r.face_for_text(font, primary, ch);
                assert!(r.has_glyph(text, ch), "{family}: {ch}");
                assert!(!r.draws_in_color(text), "{family}: {ch}");
            }
        }
    }

    #[test]
    fn each_char_keeps_its_face_after_the_cache_warms() {
        let _still = fonts::TEST_GUARD.read();
        let r = DirectWriteRasterizer::new().expect("directwrite");
        let font = Font::new("Segoe UI", 14.0);
        let font: FontRef = (&font).into();
        let primary = r.face(font).expect("segoe ui");
        let text = "Hi 안녕 🙂 세계";
        let cold: Vec<FaceId> = text
            .chars()
            .map(|ch| r.face_for_char(font, primary, ch))
            .collect();
        let warm: Vec<FaceId> = text
            .chars()
            .map(|ch| r.face_for_char(font, primary, ch))
            .collect();
        assert_eq!(cold, warm);
    }

    #[test]
    fn shaping_reads_the_face_directwrite_draws() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        let font = Font::new("Segoe UI", 14.0);
        let face = r.face((&font).into()).expect("segoe ui");
        let data = r.face_data(face).expect("font file");
        let ours = data
            .shaping_font()
            .charmap()
            .map_unicode('A')
            .map(|g| g.to_u32());
        let dw = r.get(face).expect("face").face.glyph_index('A');
        assert_eq!(ours, dw.map(u32::from));
    }

    #[test]
    fn glyphs_at_many_sizes_stay_bounded() {
        let r = DirectWriteRasterizer::new().expect("directwrite");
        let font = Font::new("Segoe UI", 14.0);
        let face = r.face((&font).into()).expect("segoe ui");
        for step in 0..1024u16 {
            r.rasterize_subpixel(face, 58, 8.0 + f32::from(step) * 0.25)
                .expect("glyph");
        }
        let glyphs = r.glyphs.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(glyphs.len() <= 512);
        assert!(glyphs.bytes <= GLYPH_BYTES);
    }
}
