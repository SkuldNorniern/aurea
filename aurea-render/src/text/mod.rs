//! Text for canvas drawing: fonts, shaping, layout, and glyphs as masks or outlines.
//!
//! [`TextRenderer`] does the work. Its caches are bounded by [`TextCacheLimits`].

pub mod color;
pub mod font;
pub mod fonts;
pub mod glyph;
pub mod layout;
pub mod outline;
pub mod platform;
pub mod shape;

mod file_backend;
pub(crate) mod system;

pub use glyph::*;
pub use layout::*;
pub use platform::*;
pub use shape::*;

// Several font sizes and display scales should coexist without cycling.
// The byte budget bounds bitmap payloads, including large glyphs; the cap only bounds bookkeeping.
pub(crate) const GLYPH_CAP: usize = 8192;
pub(crate) const GLYPH_BYTES: usize = 4 << 20;
pub(crate) const MASK_BYTES: usize = 8 << 20;
pub(crate) const SHAPED_BYTES: usize = 8 << 20;
pub(crate) const LAYOUT_BYTES: usize = 8 << 20;

/// Byte budgets of the text caches, for the whole process. Set them with
/// [`set_text_cache_limits`]. The defaults are 8 MiB for shaped runs, 8 MiB for masks, 4 MiB for
/// glyph bitmaps and 8 MiB for layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextCacheLimits {
    /// Bytes of shaped runs.
    pub shape: usize,
    /// Bytes of coverage masks of text runs.
    pub mask: usize,
    /// Bytes of glyph bitmaps.
    pub glyph: usize,
    /// Bytes of laid-out paragraphs.
    pub layout: usize,
}

impl Default for TextCacheLimits {
    fn default() -> Self {
        Self {
            shape: SHAPED_BYTES,
            mask: MASK_BYTES,
            glyph: GLYPH_BYTES,
            layout: LAYOUT_BYTES,
        }
    }
}

impl TextCacheLimits {
    /// Sets the bytes of shaped runs.
    #[must_use]
    pub const fn shape(mut self, bytes: usize) -> Self {
        self.shape = bytes;
        self
    }

    /// Sets the bytes of coverage masks.
    #[must_use]
    pub const fn mask(mut self, bytes: usize) -> Self {
        self.mask = bytes;
        self
    }

    /// Sets the bytes of glyph bitmaps.
    #[must_use]
    pub const fn glyph(mut self, bytes: usize) -> Self {
        self.glyph = bytes;
        self
    }

    /// Sets the bytes of laid-out paragraphs.
    #[must_use]
    pub const fn layout(mut self, bytes: usize) -> Self {
        self.layout = bytes;
        self
    }

    fn of(&self, kind: CacheKind) -> Option<usize> {
        match kind {
            CacheKind::Shape => Some(self.shape),
            CacheKind::Mask => Some(self.mask),
            CacheKind::Glyph => Some(self.glyph),
            CacheKind::Layout => Some(self.layout),
            CacheKind::Face => None,
        }
    }
}

static LIMITS: Mutex<Option<TextCacheLimits>> = Mutex::new(None);

/// The budgets set by [`set_text_cache_limits`], or the defaults.
///
/// ```
/// use aurea_render::text::text_cache_limits;
///
/// assert_eq!(text_cache_limits().mask, 8 << 20);
/// ```
pub fn text_cache_limits() -> TextCacheLimits {
    LIMITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .unwrap_or_default()
}

/// Sets the text caches' budgets. Caches made later take them, and live ones drop their oldest
/// entries until they fit.
///
/// ```
/// use aurea_render::text::{TextCacheLimits, set_text_cache_limits};
///
/// set_text_cache_limits(
///     TextCacheLimits::default()
///         .shape(1 << 20)
///         .mask(2 << 20)
///         .glyph(1 << 20)
///         .layout(1 << 20),
/// );
/// ```
pub fn set_text_cache_limits(limits: TextCacheLimits) {
    *LIMITS.lock().unwrap_or_else(PoisonError::into_inner) = Some(limits);
    let mut reg = registry();
    reg.prune();
    limit_registry(&reg, limits);
}

fn limit_registry(reg: &Registry, limits: TextCacheLimits) {
    for entry in &reg.caches {
        if let (Some(budget), Some(cache)) = (limits.of(entry.kind), entry.cache.upgrade()) {
            cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .set_budget(budget);
        }
    }
}

/// The budget a new cache of `kind` takes, `default` for one the limits do not cover.
pub(crate) fn budget(kind: CacheKind, default: usize) -> usize {
    text_cache_limits().of(kind).unwrap_or(default)
}

use crate::collections::HashMap;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use aurea_foundation::FastBuild;
use aurea_foundation::sync::{Mutex, MutexGuard, PoisonError};
use core::hash::Hash;
use core::sync::atomic::{AtomicUsize, Ordering};

/// Hits, misses and what a text cache holds now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextCacheStats {
    /// Lookups answered from the cache.
    pub hits: u64,
    /// Lookups that were not, and were computed.
    pub misses: u64,
    /// Entries held now.
    pub entries: usize,
    /// Bytes held now, as the cache's budget counts them.
    pub bytes: usize,
}

/// The stats of each text cache, from [`cache_stats`]. Counts cover every text renderer alive or
/// dropped in this process, so the hit and miss counts only grow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextCacheStatsSet {
    /// Shaped runs, keyed by text, font and direction.
    pub shape: TextCacheStats,
    /// Coverage masks of text runs.
    pub mask: TextCacheStats,
    /// Glyph bitmaps, from the platform rasterizer.
    pub glyph: TextCacheStats,
    /// Laid-out paragraphs, keyed by text, font and options.
    pub layout: TextCacheStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CacheKind {
    Shape,
    Mask,
    Glyph,
    Layout,
    /// Built font faces with variations. Not in the stats, but trimmed with the rest.
    Face,
}

const KINDS: usize = 5;

#[derive(Default)]
struct Tally {
    hits: AtomicUsize,
    misses: AtomicUsize,
}

/// Frames any renderer began recording, for caches to tell what was drawn lately.
static FRAMES: AtomicUsize = AtomicUsize::new(0);

/// Frames back that still count as drawn lately: room for a few windows drawing in turn.
const RECENT_FRAMES: usize = 8;

/// Marks the start of a frame's recording.
pub(crate) fn frame_begun() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) struct LruCache<K, V> {
    /// Each value with its access stamp, its bytes and the frame that last used it.
    map: HashMap<K, (V, u64, usize, usize)>,
    clock: u64,
    cap: usize,
    budget: usize,
    bytes: usize,
    tally: Arc<Tally>,
    /// Entries drawn lately are not evicted, past the caps if need be: a view with more text than
    /// the budget then keeps what it draws instead of building all of it again each frame.
    keep_recent: bool,
}

trait Measured {
    /// Entries held and bytes they count as.
    fn measure(&self) -> (usize, usize);
    /// Drops every entry.
    fn empty(&mut self);
    /// A new byte budget, dropping the oldest entries until they fit.
    fn set_budget(&mut self, budget: usize);
}

impl<K: Eq + Hash + Clone, V> Measured for LruCache<K, V> {
    fn measure(&self) -> (usize, usize) {
        (self.map.len(), self.bytes)
    }

    fn empty(&mut self) {
        self.clear();
    }

    fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        while !self.map.is_empty() && self.bytes > self.budget {
            if self.evict_oldest_batch() == 0 {
                break;
            }
        }
    }
}

struct Registered {
    kind: CacheKind,
    tally: Arc<Tally>,
    cache: Weak<Mutex<dyn Measured + Send>>,
}

#[derive(Default)]
struct Registry {
    caches: Vec<Registered>,
    /// Hits and misses of caches that were dropped, by kind.
    retired: [(u64, u64); KINDS],
}

impl Registry {
    fn prune(&mut self) {
        let retired = &mut self.retired;
        self.caches.retain(|c| {
            if c.cache.strong_count() > 0 {
                return true;
            }
            let slot = &mut retired[c.kind as usize];
            slot.0 += c.tally.hits.load(Ordering::Relaxed) as u64;
            slot.1 += c.tally.misses.load(Ordering::Relaxed) as u64;
            false
        });
    }
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    caches: Vec::new(),
    retired: [(0, 0); KINDS],
});

fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wraps `cache` in a shared lock and lists it for [`cache_stats`].
pub(crate) fn shared<K, V>(kind: CacheKind, cache: LruCache<K, V>) -> Arc<Mutex<LruCache<K, V>>>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Send + 'static,
{
    let tally = cache.tally.clone();
    let cache = Arc::new(Mutex::new(cache));
    let source = Arc::downgrade(&cache);
    let weak: Weak<Mutex<dyn Measured + Send>> = source;
    let mut reg = registry();
    reg.prune();
    reg.caches.push(Registered {
        kind,
        tally,
        cache: weak,
    });
    cache
}

/// Hits, misses, entries and bytes of each text cache, summed over every text renderer in the
/// process (the shared one that drawing uses, and any others).
///
/// ```
/// use aurea_render::text::{TextRenderer, cache_stats, font::Font};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("", 16.0);
/// renderer.render_text_subpixel("Hi", (&font).into())?;
/// renderer.render_text_subpixel("Hi", (&font).into())?;
/// assert!(cache_stats().mask.hits >= 1);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn cache_stats() -> TextCacheStatsSet {
    let mut reg = registry();
    reg.prune();
    let mut out = [TextCacheStats::default(); KINDS];
    for (slot, &(hits, misses)) in out.iter_mut().zip(reg.retired.iter()) {
        slot.hits = hits;
        slot.misses = misses;
    }
    for entry in &reg.caches {
        let slot = &mut out[entry.kind as usize];
        slot.hits += entry.tally.hits.load(Ordering::Relaxed) as u64;
        slot.misses += entry.tally.misses.load(Ordering::Relaxed) as u64;
        if let Some(cache) = entry.cache.upgrade() {
            let (entries, bytes) = cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .measure();
            slot.entries += entries;
            slot.bytes += bytes;
        }
    }
    TextCacheStatsSet {
        shape: out[CacheKind::Shape as usize],
        mask: out[CacheKind::Mask as usize],
        glyph: out[CacheKind::Glyph as usize],
        layout: out[CacheKind::Layout as usize],
    }
}

/// Empties every text cache, for when the system reports memory running low. Hit and miss counts
/// are kept.
///
/// ```
/// use aurea_render::text::{TextRenderer, cache_stats, font::Font, trim_caches};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("", 16.0);
/// renderer.render_text_subpixel("Hi", (&font).into())?;
/// trim_caches();
/// assert_eq!(cache_stats().mask.entries, 0);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn trim_caches() {
    trim_registry(&registry());
}

fn trim_registry(reg: &Registry) {
    for entry in &reg.caches {
        if let Some(cache) = entry.cache.upgrade() {
            cache.lock().unwrap_or_else(PoisonError::into_inner).empty();
        }
    }
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self::with_budget(cap, usize::MAX)
    }

    pub(crate) fn with_budget(cap: usize, budget: usize) -> Self {
        Self {
            map: HashMap::with_capacity_and_hasher(cap.min(256), FastBuild::default()),
            clock: 0,
            cap,
            budget,
            bytes: 0,
            tally: Arc::default(),
            keep_recent: false,
        }
    }

    /// Keeps the entries drawn in the last few frames, past the caps if need be.
    pub(crate) fn keeping_recent(mut self) -> Self {
        self.keep_recent = true;
        self
    }

    pub(crate) fn get(&mut self, k: &K) -> Option<&V> {
        if let Some((v, ts, _, frame)) = self.map.get_mut(k) {
            self.clock += 1;
            *ts = self.clock;
            *frame = FRAMES.load(Ordering::Relaxed);
            self.tally.hits.fetch_add(1, Ordering::Relaxed);
            Some(v)
        } else {
            self.tally.misses.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    pub(crate) fn insert(&mut self, k: K, v: V) {
        self.insert_sized(k, v, 0);
    }

    pub(crate) fn insert_sized(&mut self, k: K, v: V, bytes: usize) {
        if let Some((_, _, old, _)) = self.map.remove(&k) {
            self.bytes -= old;
        }
        // An entry over half the budget would flush everything else for one hit; not kept.
        if bytes > self.budget / 2 {
            return;
        }
        while !self.map.is_empty()
            && (self.map.len() >= self.cap || self.bytes.saturating_add(bytes) > self.budget)
        {
            if self.evict_oldest_batch() == 0 {
                break;
            }
        }
        self.clock += 1;
        self.bytes += bytes;
        self.map
            .insert(k, (v, self.clock, bytes, FRAMES.load(Ordering::Relaxed)));
    }

    /// Drops every entry. Hit and miss counts are kept.
    pub(crate) fn clear(&mut self) {
        self.map = HashMap::default();
        self.bytes = 0;
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// Drops the oldest eighth of the entries not drawn lately, in one pass, so a full cache pays
    /// one scan per batch rather than one per insert. Stamps are unique, so the cut removes
    /// exactly that many. Returns how many went: none when every entry was drawn lately.
    fn evict_oldest_batch(&mut self) -> usize {
        let now = FRAMES.load(Ordering::Relaxed);
        let keep = self.keep_recent;
        let held = |frame: usize| keep && frame.saturating_add(RECENT_FRAMES) >= now;
        let mut stamps: Vec<u64> = self
            .map
            .values()
            .filter(|(.., frame)| !held(*frame))
            .map(|(_, ts, ..)| *ts)
            .collect();
        if stamps.is_empty() {
            return 0;
        }
        let n = (stamps.len() / 8).max(1);
        let (_, &mut cutoff, _) = stamps.select_nth_unstable(n - 1);
        let bytes = &mut self.bytes;
        self.map.retain(|_, (_, ts, size, frame)| {
            if *ts <= cutoff && !held(*frame) {
                *bytes -= *size;
                false
            } else {
                true
            }
        });
        n
    }
}

#[cfg(test)]
mod tests {

    use super::LruCache;

    #[test]
    fn entries_and_bytes_both_bound_it() {
        let mut cache = LruCache::with_budget(3, 100);
        cache.insert_sized(1, (), 40);
        cache.insert_sized(2, (), 40);
        cache.get(&1);
        cache.insert_sized(3, (), 40);
        assert!(cache.get(&2).is_none(), "the oldest went to make room");
        assert_eq!((cache.len(), cache.bytes()), (2, 80));
        cache.insert_sized(4, (), 10);
        cache.insert_sized(5, (), 10);
        assert_eq!(cache.len(), 3, "and the count is kept");
        cache.insert_sized(6, (), 500);
        assert!(cache.get(&6).is_none(), "too big to keep");
        assert_eq!(cache.len(), 3, "and nothing went for it");
        let mut cache = LruCache::with_budget(3, 100);
        cache.insert_sized(6, (), 40);
        cache.insert_sized(6, (), 5);
        assert_eq!(cache.bytes(), 5, "replacing frees the old size");
    }

    #[test]
    fn what_was_drawn_lately_outlives_the_budget() {
        use super::{RECENT_FRAMES, frame_begun};
        // more text on screen than the budget holds: the frame keeps all of it
        let mut cache = LruCache::with_budget(2, 100).keeping_recent();
        for i in 0..4u32 {
            cache.insert_sized(i, (), 40);
        }
        assert_eq!(cache.len(), 4, "drawn this frame, kept past the caps");
        // once off screen for a while, it goes for what is drawn now
        for _ in 0..=RECENT_FRAMES {
            frame_begun();
        }
        cache.insert_sized(9, (), 40);
        assert!(cache.bytes() <= 100, "back within the budget");
        assert!(cache.get(&9).is_some());
    }

    #[test]
    fn full_cache_keeps_cap_and_recent_entries() {
        let mut cache = LruCache::new(16);
        for i in 0..200u32 {
            cache.insert(i, ());
            cache.get(&0);
            assert!(cache.len() <= 16);
        }
        assert!(cache.get(&0).is_some(), "touched entry survives");
        assert!(cache.get(&199).is_some(), "newest entry survives");
        assert!(cache.get(&1).is_none(), "old untouched entry is gone");
    }

    #[test]
    fn new_limits_shrink_live_caches_of_their_kind() {
        use super::{
            CacheKind, KINDS, Measured, Registered, Registry, TextCacheLimits, limit_registry,
        };
        use alloc::sync::{Arc, Weak};
        use aurea_foundation::sync::Mutex;

        let glyphs = Arc::new(Mutex::new(LruCache::with_budget(512, 10_000)));
        let faces = Arc::new(Mutex::new(LruCache::with_budget(512, 10_000)));
        let entry = |kind, cache: &Arc<Mutex<LruCache<u32, ()>>>| {
            let source = Arc::downgrade(cache);
            let weak: Weak<Mutex<dyn Measured + Send>> = source;
            let tally = cache.lock().expect("lock").tally.clone();
            Registered {
                kind,
                tally,
                cache: weak,
            }
        };
        let reg = Registry {
            caches: vec![
                entry(CacheKind::Glyph, &glyphs),
                entry(CacheKind::Face, &faces),
            ],
            retired: [(0, 0); KINDS],
        };
        for cache in [&glyphs, &faces] {
            let mut c = cache.lock().expect("lock");
            for k in 0..10u32 {
                c.insert_sized(k, (), 500);
            }
        }

        limit_registry(
            &reg,
            TextCacheLimits {
                glyph: 2000,
                ..TextCacheLimits::default()
            },
        );

        let mut g = glyphs.lock().expect("lock");
        assert!(g.bytes() <= 2000, "glyphs fit the new budget");
        assert!(g.get(&9).is_some(), "the newest stay");
        g.insert_sized(10, (), 1500);
        assert!(
            g.get(&10).is_none(),
            "and new ones over half of it are not kept"
        );
        assert_eq!(
            faces.lock().expect("lock").bytes(),
            5000,
            "faces have no limit here"
        );
    }

    #[test]
    fn trim_empties_registered_caches_and_keeps_counts() {
        use super::{CacheKind, KINDS, Measured, Registered, Registry, trim_registry};
        use alloc::sync::{Arc, Weak};
        use aurea_foundation::sync::Mutex;

        // A registry of its own, so the shared caches other tests read stay as they are.
        let cache = Arc::new(Mutex::new(LruCache::with_budget(512, 1000)));
        let source = Arc::downgrade(&cache);
        let weak: Weak<Mutex<dyn Measured + Send>> = source;
        let tally = cache.lock().expect("lock").tally.clone();
        let reg = Registry {
            caches: vec![Registered {
                kind: CacheKind::Glyph,
                tally,
                cache: weak,
            }],
            retired: [(0, 0); KINDS],
        };
        let mut c = cache.lock().expect("lock");
        c.insert_sized(1u32, (), 300);
        c.insert_sized(2, (), 300);
        assert!(c.get(&1).is_some());
        drop(c);

        trim_registry(&reg);

        let mut c = cache.lock().expect("lock");
        assert_eq!((c.len(), c.bytes()), (0, 0));
        assert_eq!(
            c.map.capacity(),
            0,
            "memory pressure also releases the hash table"
        );
        assert!(c.get(&1).is_none(), "a trimmed entry is a miss");
        c.insert_sized(3, (), 300);
        assert_eq!(c.bytes(), 300, "the cache still works after a trim");
    }
}
