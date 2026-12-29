//! Font files found on disk, drawn from their outlines: the backend everywhere but Windows.

use crate::collections::HashMap;
use crate::text::fonts::Keeper;
use crate::text::glyph::{FaceData, FaceId, FontBytes, GlyphCoverage, GlyphKey, Synthetic, Want};
use crate::text::outline::outline_coverage;
use crate::text::platform::{FontRef, PlatformTextRasterizer, SubpixelGlyph, variation_hash};
use crate::text::system::{Installed, PathBuf, WeakBytes, file_bytes};
use crate::text::{CacheKind, GLYPH_BYTES, GLYPH_CAP, LruCache, budget, shared};
use crate::text::{color, fonts};
use crate::types::{FontStyle, FontVariation, FontWeight};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use aurea_foundation::sync::PoisonError;
use aurea_foundation::sync::{LazyLock, Mutex};
use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::numeric::f32_to_u8_clamped;
use littra::emoji::presentation;
use mantissa::round;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    family_hash: u64,
    weight: FontWeight,
    style: FontStyle,
    variations: u64,
    /// Whether a bold the family lacks may be made up: two fonts that differ only here get
    /// different faces.
    synthetic_bold: bool,
    generation: u64,
}

impl FontKey {
    fn from_font(font: FontRef) -> Self {
        use aurea_foundation::FastHasher;
        use core::hash::{Hash, Hasher};

        let mut hasher = FastHasher::default();
        for c in font.family.chars().flat_map(char::to_lowercase) {
            c.hash(&mut hasher);
        }
        Self {
            family_hash: hasher.finish(),
            weight: font.weight,
            style: font.style,
            variations: font.variation_hash(),
            synthetic_bold: font.synthetic_bold,
            generation: fonts::generation(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FaceSource {
    /// A file, and which of its faces.
    File(PathBuf, u32),
    Embedded,
    Registered(u32),
}

/// How to build a face again, so one evicted from [`VARIED_FACES`] keeps its id.
struct Recipe {
    source: FaceSource,
    variations: Vec<FontVariation>,
    synthetic: Synthetic,
}

/// Variation faces built at once. Each holds a parsed font, so without a bound an animated axis
/// would grow memory with every value it passes through.
const VARIED_FACES: usize = 64;

#[derive(Default)]
struct Ids {
    by_key: HashMap<(FaceSource, u64, Synthetic), FaceId>,
    /// Indexed by face id. Ids are handed out in order and never reused, so a cache keyed by one
    /// keeps meaning the same face after it is evicted.
    recipes: Vec<Recipe>,
}

/// The faces built so far. Locked in the order of the fields.
struct Faces {
    ids: Mutex<Ids>,
    /// Faces without variations. Few, and fallbacks rely on them, so they are never evicted.
    pinned: Mutex<HashMap<FaceId, Arc<FaceData>>>,
    /// Faces with variations, the least recently used built again when next needed.
    varied: Arc<Mutex<LruCache<FaceId, Arc<FaceData>>>>,
}

impl Keeper for Faces {
    fn forget(&self, gone: &[u32]) {
        let mut ids = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pinned = self.pinned.lock().unwrap_or_else(PoisonError::into_inner);
        let mut varied = self.varied.lock().unwrap_or_else(PoisonError::into_inner);
        ids.by_key.retain(|(source, ..), face| {
            let keep = !matches!(source, FaceSource::Registered(id) if gone.contains(id));
            if !keep {
                pinned.remove(face);
                varied.remove(face);
            }
            keep
        });
    }
}

pub struct FontFileRasterizer {
    /// The installed fonts. Read on the first family asked for by name, or the first emoji asked
    /// for as text that no fallback has; other text never pays for it.
    system: &'static Installed,
    faces: Arc<Faces>,
    /// Font file bytes by file. Weak, so the last face using a file frees it.
    file_bytes: Mutex<HashMap<PathBuf, WeakBytes>>,
    /// The face of each file asked for as a fallback, or `None` when it did not load.
    file_faces: Mutex<HashMap<PathBuf, Option<FaceId>>>,
    font_cache: Mutex<LruCache<FontKey, FaceId>>,
    subpixel_cache: Arc<Mutex<LruCache<GlyphKey, Arc<SubpixelGlyph>>>>,
}

static EMBEDDED: LazyLock<Arc<Vec<u8>>> =
    LazyLock::new(|| Arc::new(include_bytes!("../../fonts/Tuffy.ttf").to_vec()));

impl FontFileRasterizer {
    pub fn new() -> Self {
        let faces = Arc::new(Faces {
            ids: Mutex::new(Ids::default()),
            pinned: Mutex::new(HashMap::default()),
            varied: shared(CacheKind::Face, LruCache::new(VARIED_FACES)),
        });
        fonts::watch(&faces);
        Self {
            system: Installed::shared(),
            faces,
            file_bytes: Mutex::new(HashMap::default()),
            file_faces: Mutex::new(HashMap::default()),
            font_cache: Mutex::new(LruCache::new(32)),
            subpixel_cache: shared(
                CacheKind::Glyph,
                LruCache::with_budget(GLYPH_CAP, budget(CacheKind::Glyph, GLYPH_BYTES)),
            ),
        }
    }

    fn get(&self, face: FaceId) -> AureaResult<Arc<FaceData>> {
        if let Some(pinned) = self
            .faces
            .pinned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&face)
        {
            return Ok(pinned.clone());
        }
        if let Some(hit) = self
            .faces
            .varied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&face)
            .cloned()
        {
            return Ok(hit);
        }
        let (source, variations, synthetic) = self.recipe(face)?;
        // held while building, so a font taken out meanwhile does not come back in
        let mut varied = self
            .faces
            .varied
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let built = self
            .build(&source, &variations, synthetic)
            .ok_or(AureaError::RenderingFailed)?;
        let built = Arc::new(built);
        varied.insert(face, built.clone());
        Ok(built)
    }

    /// The bytes of `source`, shared with every face of it still alive, and which face it is.
    fn bytes(&self, source: &FaceSource) -> Option<(FontBytes, u32)> {
        match source {
            FaceSource::Embedded => Some((EMBEDDED.clone(), 0)),
            FaceSource::Registered(id) => fonts::get(*id).map(|f| (f.bytes.clone(), f.index)),
            FaceSource::File(path, index) => {
                let mut shared = self
                    .file_bytes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(bytes) = shared.get(path).and_then(Weak::upgrade) {
                    return Some((bytes, *index));
                }
                let bytes = file_bytes(path)?;
                shared.retain(|_, weak| weak.strong_count() > 0);
                shared.insert(path.clone(), Arc::downgrade(&bytes));
                Some((bytes, *index))
            }
        }
    }
    fn build(
        &self,
        source: &FaceSource,
        variations: &[FontVariation],
        synthetic: Synthetic,
    ) -> Option<FaceData> {
        let (bytes, index) = self.bytes(source)?;
        FaceData::new(bytes, index, variations).map(|data| data.with_synthetic(synthetic))
    }

    fn recipe(&self, face: FaceId) -> AureaResult<(FaceSource, Vec<FontVariation>, Synthetic)> {
        let ids = self
            .faces
            .ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let recipe = ids
            .recipes
            .get(face.0 as usize)
            .ok_or(AureaError::RenderingFailed)?;
        Ok((
            recipe.source.clone(),
            recipe.variations.clone(),
            recipe.synthetic,
        ))
    }

    /// `face` as `font` needs it: the same file made bold or oblique where it has no such face,
    /// else `face`. A picture font is never changed.
    fn adapt(&self, face: FaceId, font: FontRef) -> FaceId {
        let Ok(data) = self.get(face) else {
            return face;
        };
        let mut want = data.synthetic_for(Want::of(font));
        if want == data.synthetic() {
            return face;
        }
        if color::colored(&data) {
            want = Synthetic::NONE;
        }
        let Ok((source, variations, _)) = self.recipe(face) else {
            return face;
        };
        self.load_as(source, &variations, want).unwrap_or(face)
    }

    /// The id of `source` at `variations`, built now if it is new. A face with variations may be
    /// evicted later and is then built again under the same id.
    fn load(&self, source: FaceSource, variations: &[FontVariation]) -> Option<FaceId> {
        self.load_as(source, variations, Synthetic::NONE)
    }

    fn load_as(
        &self,
        source: FaceSource,
        variations: &[FontVariation],
        synthetic: Synthetic,
    ) -> Option<FaceId> {
        let key = (source, variation_hash(variations), synthetic);
        // held to the end, so a font taken out meanwhile does not come back in
        let mut ids = self
            .faces
            .ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(&id) = ids.by_key.get(&key) {
            return Some(id);
        }
        let Some(face) = self.build(&key.0, variations, synthetic) else {
            log::warn!("font: cannot load {:?}", key.0);
            return None;
        };
        let face = Arc::new(face);
        let id = FaceId(u32::try_from(ids.recipes.len()).ok()?);
        ids.recipes.push(Recipe {
            source: key.0.clone(),
            variations: variations.to_vec(),
            synthetic,
        });
        ids.by_key.insert(key, id);
        if variations.is_empty() {
            self.faces
                .pinned
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id, face);
        } else {
            self.faces
                .varied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id, face);
        }
        Some(id)
    }
    /// The first installed fallback face for text. An emoji font has no letters.
    fn system_fallback(&self) -> Option<FaceId> {
        self.system
            .fallbacks()
            .iter()
            .filter_map(|path| self.load_file(path))
            .find(|&face| self.has_glyph(face, 'a'))
    }

    /// The first installed fallback face that draws `ch`.
    fn fallback_covering(&self, ch: char) -> Option<FaceId> {
        self.system
            .fallbacks()
            .iter()
            .filter_map(|path| self.load_file(path))
            .find(|&face| self.has_glyph(face, ch))
    }

    /// The first fallback that draws `ch` from a color picture.
    fn color_fallback(&self, ch: char) -> Option<FaceId> {
        self.system
            .fallbacks()
            .iter()
            .filter_map(|path| self.load_file(path))
            .find(|&face| self.has_glyph(face, ch) && self.has_color(face))
    }

    /// The first fallback that draws `ch` as an outline.
    fn text_fallback(&self, ch: char) -> Option<FaceId> {
        self.system
            .fallbacks()
            .iter()
            .filter_map(|path| self.load_file(path))
            .find(|&face| self.has_glyph(face, ch) && !self.has_color(face))
    }

    /// `primary` when it has `ch`, else a registered font that does, else the first fallback that
    /// does, else `primary`.
    fn face_with_glyph(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        if self.has_glyph(primary, ch) {
            return primary;
        }
        if let Some(face) = fonts::covering(font, ch)
            && let Some(id) =
                self.load(FaceSource::Registered(face.id), &face.info.variations(font))
        {
            return self.adapt(id, font);
        }
        self.fallback_covering(ch)
            .map_or(primary, |face| self.adapt(face, font))
    }

    /// Whether `face` keeps glyphs as color pictures.
    fn has_color(&self, face: FaceId) -> bool {
        self.get(face).is_ok_and(|data| color::colored(&data))
    }

    /// The face of the file at `path`, with no variations. A file that fails is not read again.
    fn load_file(&self, path: &PathBuf) -> Option<FaceId> {
        if let Some(&hit) = self
            .file_faces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
        {
            return hit;
        }
        let face = self.load(FaceSource::File(path.clone(), 0), &[]);
        self.file_faces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.clone(), face);
        face
    }

    fn has_glyph(&self, face: FaceId, ch: char) -> bool {
        self.get(face).is_ok_and(|f| f.has_char(ch))
    }

    fn load_for_key(&self, font: FontRef) -> AureaResult<FaceId> {
        if let Some(face) = fonts::find(font)
            && let Some(id) =
                self.load(FaceSource::Registered(face.id), &face.info.variations(font))
        {
            return Ok(id);
        }
        if let Some(id) = self.load_installed(font) {
            return Ok(id);
        }
        self.system_fallback()
            .or_else(|| self.load(FaceSource::Embedded, &[]))
            .ok_or(AureaError::RenderingFailed)
    }
    /// The installed face of `font`, by the names faces give themselves.
    fn load_installed(&self, font: FontRef) -> Option<FaceId> {
        let found = self.system.find(font)?;
        self.load(FaceSource::File(found.path, found.index), &found.variations)
    }

    /// An installed face of any family that draws the emoji `ch` without colour.
    fn installed_text(&self, font: FontRef, ch: char) -> Option<FaceId> {
        let found = self.system.find_text(font, ch)?;
        self.load(FaceSource::File(found.path, found.index), &found.variations)
    }
}

impl Default for FontFileRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformTextRasterizer for FontFileRasterizer {
    fn face(&self, font: FontRef) -> AureaResult<FaceId> {
        let key = FontKey::from_font(font);
        if let Some(&hit) = self
            .font_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return Ok(hit);
        }
        let id = self.adapt(self.load_for_key(font)?, font);
        self.font_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, id);
        Ok(id)
    }

    #[cfg(feature = "std")]
    fn face_file(&self, face: FaceId) -> Option<(PathBuf, u32)> {
        match self.recipe(face).ok()?.0 {
            FaceSource::File(path, index) => Some((path, index)),
            FaceSource::Registered(id) => {
                let face = fonts::get(id)?;
                Some((face.path.clone()?, face.index))
            }
            FaceSource::Embedded => None,
        }
    }

    fn face_for_char(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        if ch.is_whitespace() || ch.is_control() {
            return primary;
        }
        // an emoji comes in color where a font has it so, before the primary's outline of it
        if presentation(ch) {
            return self.face_for_emoji(font, primary, ch);
        }
        self.face_with_glyph(font, primary, ch)
    }

    fn face_for_text(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        if self.has_glyph(primary, ch) && !self.has_color(primary) {
            return primary;
        }
        if let Some(face) = fonts::covering(font, ch)
            && let Some(id) =
                self.load(FaceSource::Registered(face.id), &face.info.variations(font))
            && !self.has_color(id)
        {
            return self.adapt(id, font);
        }
        if let Some(face) = self.text_fallback(ch) {
            return self.adapt(face, font);
        }
        let face = self.face_with_glyph(font, primary, ch);
        if !self.has_color(face) {
            return face;
        }
        // only a color font so far: the rest of the installed fonts come before it
        self.installed_text(font, ch)
            .map_or(face, |text| self.adapt(text, font))
    }

    fn face_for_emoji(&self, font: FontRef, primary: FaceId, ch: char) -> FaceId {
        if !self.has_color(primary) {
            // registered fonts come before the system's
            if let Some(face) = fonts::covering_in_color(font, ch)
                && let Some(id) =
                    self.load(FaceSource::Registered(face.id), &face.info.variations(font))
            {
                return id;
            }
            if let Some(face) = self.color_fallback(ch) {
                return face;
            }
        }
        self.face_with_glyph(font, primary, ch)
    }

    fn face_data(&self, face: FaceId) -> AureaResult<Arc<FaceData>> {
        self.get(face)
    }

    fn draws_in_color(&self, face: FaceId) -> bool {
        self.has_color(face)
    }

    fn system_families(&self) -> Vec<String> {
        self.system.families()
    }

    fn face_metrics(&self, face: FaceId, size: f32) -> (f32, f32) {
        self.get(face).map_or((size * 0.8, size * 0.2), |f| {
            let m = f.metrics(size);
            (m.ascent, m.descent)
        })
    }

    fn rasterize_subpixel(
        &self,
        face: FaceId,
        glyph: u16,
        size: f32,
    ) -> AureaResult<Arc<SubpixelGlyph>> {
        let key = GlyphKey::new(face, glyph, size);
        if let Some(hit) = self
            .subpixel_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned()
        {
            return Ok(hit);
        }

        let glyph = outline_subpixel(self.get(face)?.as_ref(), glyph, size);
        let bytes = glyph.coverage.len();
        let g = Arc::new(glyph);
        self.subpixel_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert_sized(key, g.clone(), bytes);
        Ok(g)
    }

    fn rasterize_gray(&self, face: FaceId, glyph: u16, size: f32) -> AureaResult<GlyphCoverage> {
        Ok(outline_coverage(self.get(face)?.as_ref(), glyph, size, 1.0))
    }
}

pub(crate) fn outline_subpixel(data: &FaceData, glyph: u16, size: f32) -> SubpixelGlyph {
    let cov = outline_coverage(data, glyph, size, 3.0);
    if cov.width == 0 || cov.height == 0 {
        return SubpixelGlyph {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            coverage: Vec::new(),
        };
    }
    // room for the filter's reach on each side, so no edge loses its fringe
    let reach = 2;
    let left = (cov.left - reach).div_euclid(3);
    let shift = (cov.left - left * 3).unsigned_abs() as usize;
    let dev_w = (shift + cov.width as usize + reach.unsigned_abs() as usize).div_ceil(3);
    let (sub_w, dev_h) = (dev_w * 3, cov.height as usize);
    let mut acc = vec![0f32; sub_w * dev_h];
    for (y, row) in cov.coverage.chunks_exact(cov.width as usize).enumerate() {
        for (x, &c) in row.iter().enumerate() {
            acc[y * sub_w + shift + x] = f32::from(c) / 255.0;
        }
    }
    SubpixelGlyph {
        width: u32::try_from(dev_w).expect("glyph width fits in u32"),
        height: cov.height,
        left,
        top: cov.top,
        coverage: lcd_filter(&acc, sub_w, dev_h),
    }
}

fn lcd_filter(acc: &[f32], sub_w: usize, dev_h: usize) -> Vec<u8> {
    const FILT: [f32; 5] = [
        8.0 / 256.0,
        77.0 / 256.0,
        86.0 / 256.0,
        77.0 / 256.0,
        8.0 / 256.0,
    ];
    let mut coverage = vec![0u8; sub_w * dev_h];
    for y in 0..dev_h {
        let row = y * sub_w;
        for x in 0..sub_w {
            let s: f32 = FILT
                .iter()
                .enumerate()
                .map(|(k, w)| {
                    let xi = x as isize + k as isize - 2;
                    if xi >= 0 && xi.unsigned_abs() < sub_w {
                        acc[row + xi.unsigned_abs()] * w
                    } else {
                        0.0
                    }
                })
                .sum();
            coverage[y * sub_w + x] = f32_to_u8_clamped(round(s * 255.0));
        }
    }
    coverage
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "system-fonts")]
    use crate::text::system::fallback_stems;
    use crate::text::{KINDS, Measured, Registered, Registry, trim_registry};
    use crate::types::Font;
    #[cfg(feature = "std")]
    use std::{
        env::temp_dir,
        fs::{create_dir_all, remove_dir_all, remove_file, write},
        process::id,
    };

    fn variation(value: f32) -> FontVariation {
        FontVariation {
            tag: *b"wght",
            value,
        }
    }

    #[test]
    fn the_lcd_filter_keeps_all_the_ink_at_any_offset() {
        let data = FaceData::new(EMBEDDED.clone(), 0, &[]).expect("Tuffy");
        let glyph = data.glyph_index('l');
        // across sizes the stem's edges fall at every subpixel offset
        for step in 0..300u16 {
            let size = 12.0 + f32::from(step) / 100.0;
            let ink = |c: &[u8]| c.iter().map(|&v| u32::from(v)).sum::<u32>();
            let gray = outline_coverage(&data, glyph, size, 3.0);
            let filtered = outline_subpixel(&data, glyph, size);
            // the taps sum to one: only rounding, half a step per output, may differ
            let slack = u32::try_from(filtered.coverage.len() / 2).unwrap_or(u32::MAX);
            assert!(
                ink(&filtered.coverage).abs_diff(ink(&gray.coverage)) <= slack,
                "{size} px: {} of {}",
                ink(&filtered.coverage),
                ink(&gray.coverage)
            );
        }
    }

    #[test]
    fn variation_faces_stay_bounded_and_come_back_under_their_id() {
        let r = FontFileRasterizer::new();
        let plain = r.load(FaceSource::Embedded, &[]).expect("plain face");
        let first = r
            .load(FaceSource::Embedded, &[variation(100.0)])
            .expect("varied face");
        let h = r.get(first).expect("face").glyph_index('H');
        let before = r.rasterize_gray(first, h, 24.0).expect("coverage");
        for i in 0..500u16 {
            let id = r
                .load(FaceSource::Embedded, &[variation(f32::from(i) + 1000.0)])
                .expect("varied face");
            assert_ne!(id, first, "ids are not reused");
            assert!(
                r.faces
                    .varied
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .len()
                    <= VARIED_FACES
            );
        }
        assert!(
            r.faces
                .varied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&first)
                .is_none(),
            "the oldest face was evicted"
        );
        assert_eq!(
            r.load(FaceSource::Embedded, &[variation(100.0)]),
            Some(first),
            "the same variation keeps its id"
        );
        let after = r.rasterize_gray(first, h, 24.0).expect("coverage");
        assert_eq!(
            (after.width, after.height, after.left, after.top),
            (before.width, before.height, before.left, before.top)
        );
        assert_eq!(after.coverage, before.coverage);
        assert_eq!(
            r.load(FaceSource::Embedded, &[]),
            Some(plain),
            "plain faces are never evicted"
        );
        assert!(
            r.faces
                .pinned
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&plain)
        );
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn faces_of_one_file_share_its_bytes_until_the_last_is_dropped() {
        let path = temp_dir().join(format!("aurea-shared-{}.ttf", id()));
        write(&path, EMBEDDED.as_slice()).expect("write font");
        let source = FaceSource::File(path.clone(), 0);
        let r = FontFileRasterizer::new();
        let plain = r.load(source.clone(), &[]).expect("plain face");
        let varied = r
            .load(source.clone(), &[variation(700.0)])
            .expect("varied face");
        let bytes_at = |face: FaceId| r.face_data(face).expect("data").bytes().as_ptr();
        assert_eq!(bytes_at(plain), bytes_at(varied));
        let weak = r
            .file_bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&path)
            .cloned()
            .expect("tracked");
        assert!(weak.upgrade().is_some());
        drop(r);
        let _ = remove_file(&path);
        assert!(
            weak.upgrade().is_none(),
            "dropping the faces frees the file"
        );
    }

    #[test]
    fn trim_drops_variation_faces_and_they_are_built_again() {
        let r = FontFileRasterizer::new();
        let face = r
            .load(FaceSource::Embedded, &[variation(300.0)])
            .expect("varied face");
        let h = r.get(face).expect("face").glyph_index('H');
        let before = r.rasterize_gray(face, h, 24.0).expect("coverage");
        let tally = r
            .faces
            .varied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tally
            .clone();
        let source = Arc::downgrade(&r.faces.varied);
        let weak: Weak<Mutex<dyn Measured + Send>> = source;
        let reg = Registry {
            caches: vec![Registered {
                kind: CacheKind::Face,
                tally,
                cache: weak,
            }],
            retired: [(0, 0); KINDS],
        };
        trim_registry(&reg);
        assert_eq!(
            r.faces
                .varied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
            0
        );
        let again = r.rasterize_gray(face, h, 24.0).expect("coverage");
        assert_eq!(again.coverage, before.coverage);
    }

    #[cfg(feature = "std")]
    #[test]
    fn a_fallback_that_fails_to_load_is_read_once() {
        let root = temp_dir().join(format!("aurea-broken-fallback-{}", id()));
        create_dir_all(&root).expect("create font dir");
        let path = root.join("broken.ttf");
        write(&path, b"nope").expect("write");
        let r = FontFileRasterizer::new();
        assert_eq!(r.load_file(&path), None);
        write(&path, EMBEDDED.as_slice()).expect("write font");
        let again = r.load_file(&path);
        let fresh = FontFileRasterizer::new().load_file(&path);
        let _ = remove_file(&path);
        let _ = remove_dir_all(&root);
        assert_eq!(
            again, None,
            "the failure is kept, the file is not read again"
        );
        assert!(fresh.is_some(), "a new rasterizer reads the now valid file");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn a_missing_glyph_comes_from_a_fallback() {
        let r = FontFileRasterizer::new();
        let font = Font::new("__no_such_font__", 14.0);
        let primary = r.face((&font).into()).expect("some font");
        let covered = r.fallback_covering('가').is_some();
        let drawn = r.face_for_char((&font).into(), primary, '가');
        assert_eq!(r.has_glyph(drawn, '가'), covered);
        assert_eq!(r.face_for_char((&font).into(), primary, ' '), primary);
    }

    /// Tuffy with `chars` alone, each drawn as its A; with `color`, also an empty `sbix` table.
    #[cfg(feature = "system-fonts")]
    fn symbol_font(chars: &[char], color: bool) -> Vec<u8> {
        let mut font = EMBEDDED.to_vec();
        let mut replace = |old: &[u8; 4], new: &[u8; 4], table: &[u32]| {
            let (tags, _) = font.as_chunks::<4>();
            let at = tags.iter().position(|tag| tag == old).expect("table") * 4;
            font.resize(font.len().next_multiple_of(4), 0);
            let start = u32::try_from(font.len()).expect("small");
            let len = u32::try_from(table.len() * 4).expect("small");
            font[at..at + 4].copy_from_slice(new);
            font[at + 8..at + 12].copy_from_slice(&start.to_be_bytes());
            font[at + 12..at + 16].copy_from_slice(&len.to_be_bytes());
            font.extend(table.iter().flat_map(|word| word.to_be_bytes()));
        };
        let count = u32::try_from(chars.len()).expect("few");
        // one full Unicode subtable, in format 12
        let mut cmap = vec![1, 0x0003_000A, 12, 12 << 16, 16 + count * 12, 0, count];
        cmap.extend(chars.iter().flat_map(|&ch| [ch.into(), ch.into(), 36]));
        replace(b"cmap", b"cmap", &cmap);
        if color {
            replace(b"prop", b"sbix", &[1 << 16, 0]);
        }
        font
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn an_emoji_font_alone_leaves_letters_to_the_embedded_face() {
        let root = temp_dir().join(format!("aurea-only-emoji-{}", id()));
        create_dir_all(&root).expect("create font dir");
        for stem in fallback_stems() {
            write(root.join(format!("{stem}.ttf")), symbol_font(&['⌚'], true)).expect("write");
        }
        let r = FontFileRasterizer {
            system: Box::leak(Box::new(Installed::in_dir(root.clone()))),
            ..FontFileRasterizer::new()
        };
        let font = Font::new("", 14.0);
        let face = r.face((&font).into()).expect("a face");
        let watch = r.face_for_emoji((&font).into(), face, '⌚');
        let color = r.has_color(watch);
        remove_dir_all(&root).expect("remove");
        assert!(r.has_glyph(face, 'M'));
        assert!(color, "the emoji still come from it");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn an_emoji_asked_for_as_text_comes_from_any_font_without_color() {
        let root = temp_dir().join(format!("aurea-text-emoji-{}", id()));
        create_dir_all(&root).expect("create font dir");
        let file = |name: &str, chars: &[char], color| {
            let path = root.join(name);
            write(&path, symbol_font(chars, color)).expect("write font");
            path
        };
        let color = file("a.ttf", &['⌚', '⌛', '⏰'], true);
        // a font with a box for every character draws none of them
        file("b.ttf", &['⌚', '⌛', '⏰', '\u{10FFFD}'], false);
        let plain = file("c.ttf", &['⌚', '⌛'], false);
        let r = FontFileRasterizer {
            system: Box::leak(Box::new(Installed::in_dir(root.clone()))),
            ..FontFileRasterizer::new()
        };
        let font = Font::new("", 14.0);
        let color = r.load_file(&color).expect("color font");
        assert!(r.has_color(color));
        let text = |ch| r.face_for_text((&font).into(), color, ch);
        let watch = text('⌚');
        let plain = r.load_file(&plain);
        remove_dir_all(&root).expect("remove");
        assert_eq!(Some(watch), plain);
        assert_eq!(text('⌛'), watch, "found without reading the fonts again");
        assert_eq!(text('⏰'), color, "no other font has it");
        assert_eq!(r.face_for_emoji((&font).into(), color, '⌚'), color);
    }

    #[test]
    fn a_varied_face_is_drawn_from_its_outlines() {
        let r = FontFileRasterizer::new();
        let at = |weight: f32| {
            let font = Font::new("Bahnschrift", 24.0).variation("wght", weight);
            let face = r.face((&font).into()).expect("some face");
            let f = r.get(face).expect("loaded");
            (face, !f.coords().is_empty(), f.glyph_index('H'))
        };
        let ((light, varied, h), (heavy, _, _)) = (at(300.0), at(700.0));
        #[cfg(all(windows, feature = "system-fonts"))]
        assert!(varied, "Bahnschrift varies");
        if !varied {
            return;
        }
        assert_ne!(light, heavy);
        let ink = |face| {
            let g = r.rasterize_gray(face, h, 24.0).expect("gray");
            assert_eq!(g.coverage.len(), (g.width * g.height) as usize);
            g.coverage.iter().map(|&c| u32::from(c)).sum::<u32>()
        };
        assert!(ink(heavy) > ink(light) * 5 / 4);
        let sub = r.rasterize_subpixel(heavy, h, 24.0).expect("subpixel");
        assert_eq!(sub.coverage.len(), (sub.width * sub.height * 3) as usize);
        assert!(sub.coverage.iter().any(|&c| c > 200));
    }

    // Cambria and Cambria Math are two faces of one file, Arial Black a file of its own beside
    // arial.ttf, and Segoe UI Emoji beside segoeui.ttf.
    #[cfg(all(windows, feature = "system-fonts"))]
    #[test]
    fn the_exact_face_of_an_installed_font_is_found() {
        use skrifa::MetadataProvider;
        use skrifa::raw::types::NameId;

        let r = FontFileRasterizer::new();
        let family_of = |family: &str| {
            let font = Font::new(family, 14.0);
            let face = r.load_installed((&font).into())?;
            let data = r.get(face).expect("data");
            let parsed = skrifa::FontRef::from_index(data.bytes(), data.index()).expect("font");
            let name = parsed
                .localized_strings(NameId::FAMILY_NAME)
                .english_or_first()?;
            Some(name.chars().collect::<String>())
        };
        for family in ["Cambria Math", "Cambria", "Arial Black", "Segoe UI Emoji"] {
            assert_eq!(family_of(family).as_deref(), Some(family));
        }
        assert_eq!(family_of("__no_such_font__"), None);
    }

    #[cfg(all(windows, feature = "system-fonts"))]
    #[test]
    fn a_weight_picks_its_face_within_a_family() {
        use skrifa::raw::TableProvider;

        let r = FontFileRasterizer::new();
        let weight_of = |weight| {
            let font = Font::new("Segoe UI", 14.0).weight(weight);
            let face = r.load_installed((&font).into()).expect("segoe ui");
            let data = r.get(face).expect("data");
            let parsed = skrifa::FontRef::from_index(data.bytes(), data.index()).expect("font");
            parsed.os2().expect("weight table").us_weight_class()
        };
        assert!(weight_of(FontWeight::Bold) > weight_of(FontWeight::Normal));
    }

    #[cfg(all(target_os = "macos", feature = "system-fonts"))]
    #[test]
    fn arabic_hebrew_and_thai_fall_back_to_a_face_that_draws_them() {
        let r = FontFileRasterizer::new();
        for ch in ['\u{645}', '\u{5E2}', '\u{E01}'] {
            assert!(
                r.fallback_covering(ch).is_some(),
                "no fallback draws {ch:?}"
            );
        }
    }
}
