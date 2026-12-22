//! LRU cache of the image textures a GPU renderer uploads, with its limits and stats.

use crate::collections::{HashMap, HashSet};
use alloc::sync::Arc;
use alloc::vec::Vec;

use aurea_foundation::{AureaError, AureaResult};

use crate::types::GpuTexture;

use super::backend::Gpu2dBackend;

/// Default maximum number of concurrently cached textures. Each text run and path mask is one,
/// so a busy UI holds hundreds; ZenGPU binds up to 1024.
pub const DEFAULT_CACHE_CAP: usize = 512;

/// Default maximum GPU bytes of cached textures. A texture pinned in the current frame may take
/// the cache past this, since it cannot be dropped while the frame draws it.
pub const DEFAULT_CACHE_BYTES: usize = 256 << 20;

/// Past this many remembered app-texture bindings the map starts over, costing one rebind each.
const BOUND_CAP: usize = 1024;

/// Limits on the image textures a renderer caches. The textures the current frame draws stay even
/// above either limit. App textures are not counted.
///
/// Default: 512 textures, 256 MiB.
///
/// ```
/// use aurea_render::GpuCacheLimits;
///
/// let small = GpuCacheLimits::new(16, 32 << 20);
/// assert!(small.max_textures < GpuCacheLimits::default().max_textures);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuCacheLimits {
    /// Most cached textures.
    pub max_textures: usize,
    /// Most RGBA8 bytes, mip levels included. Driver alignment and allocator overhead are not
    /// counted.
    pub max_bytes: usize,
}

impl Default for GpuCacheLimits {
    fn default() -> Self {
        Self {
            max_textures: DEFAULT_CACHE_CAP,
            max_bytes: DEFAULT_CACHE_BYTES,
        }
    }
}

impl GpuCacheLimits {
    /// Limits of `max_textures` cached textures and `max_bytes` of them.
    pub const fn new(max_textures: usize, max_bytes: usize) -> Self {
        Self {
            max_textures,
            max_bytes,
        }
    }
}

/// The image textures a renderer holds, as estimated bytes. Driver allocation sizes and resources
/// already handed back to the backend are not counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuCacheStats {
    /// Cached textures.
    pub textures: usize,
    /// Their payload bytes.
    pub bytes: usize,
    /// Old textures still needed by a frame that upgraded them to mipmapped ones.
    pub retired_textures: usize,
    /// Their payload bytes.
    pub retired_bytes: usize,
    /// Limits in force.
    pub limits: GpuCacheLimits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    data_ptr: usize,
    data_len: usize,
    width: u32,
    height: u32,
}

impl CacheKey {
    fn from_pixels(data: &Arc<[u8]>, width: u32, height: u32) -> Self {
        Self {
            data_ptr: data.as_ptr() as usize,
            data_len: data.len(),
            width,
            height,
        }
    }
}

/// How an image goes up: an R8 mask, plain RGBA, RGBA with mips, or RGBA as a tile in an array
/// shared with others, with mips or without.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Mask,
    Plain,
    Mipmapped,
    Tiled,
    TiledMipmapped,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Mask,
        Self::Plain,
        Self::Mipmapped,
        Self::Tiled,
        Self::TiledMipmapped,
    ];

    /// How a colour image with mips goes up: as a tile when `backend` pools its size with mips and
    /// only an image draw samples it.
    fn mipped<B: Gpu2dBackend>(role: Role, backend: &B, width: u32, height: u32) -> Self {
        if role == Role::Picture && backend.pools_mipmapped_tiles(width, height) {
            Self::TiledMipmapped
        } else {
            Self::Mipmapped
        }
    }

    /// Uploads `group` as this kind, with the slots in order.
    fn upload<B: Gpu2dBackend>(
        self,
        backend: &mut B,
        group: &[(u32, u32, &[u8])],
    ) -> AureaResult<Vec<u32>> {
        match self {
            Self::Mask => backend.upload_masks(group),
            Self::Plain => backend.upload_images(group),
            Self::Mipmapped => backend.upload_images_mipmapped(group),
            Self::Tiled => backend.upload_tiles(group),
            Self::TiledMipmapped => backend.upload_tiles_mipmapped(group),
        }
    }

    fn has_mips(self) -> bool {
        matches!(self, Self::Mipmapped | Self::TiledMipmapped)
    }

    /// How a colour image without mips goes up: as a tile when `backend` pools its size and only
    /// an image draw samples it.
    fn flat<B: Gpu2dBackend>(role: Role, backend: &B, width: u32, height: u32) -> Self {
        if role == Role::Picture && backend.pools_tiles(width, height) {
            Self::Tiled
        } else {
            Self::Plain
        }
    }
}

/// What a texture is drawn as. Only images can sample a tile's array layer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Picture,
    Other,
}

/// An upload the cache has yet to make: the pixels, their size and how they go up.
struct Fresh<'a> {
    key: CacheKey,
    pixels: &'a Arc<[u8]>,
    width: u32,
    height: u32,
    kind: Kind,
}

/// Pixels, size and whether the draw is smooth.
type PlainUpload<'a> = (&'a Arc<[u8]>, (u32, u32), bool);

struct Entry {
    slot: u32,
    keepalive: Arc<[u8]>,
    last_used: u64,
    frame: u64,
    resolved_frame: u64,
    mipmapped: bool,
    /// Whether the texture is a tile, which only an image draw can sample.
    tiled: bool,
    bytes: usize,
}

/// The `(width, height, pixels)` a backend upload takes, for `fresh` cache entries.
fn uploads<'a>(fresh: &[Fresh<'a>]) -> Vec<(u32, u32, &'a [u8])> {
    fresh
        .iter()
        .map(|f| (f.width, f.height, &f.pixels[..]))
        .collect()
}

/// Whether `pixels` is a one-byte-a-pixel coverage mask rather than RGBA.
fn is_mask(pixels: &[u8], width: u32, height: u32) -> bool {
    pixels.len() == width as usize * height as usize
}

/// RGBA8 payload of every allocated mip. Skinny images approach twice the base
/// size, so the usual four-thirds approximation undercounts them substantially.
fn texture_bytes(mut width: u32, mut height: u32, mipmapped: bool) -> usize {
    if width == 0 || height == 0 {
        return 0;
    }
    let mut bytes = 0usize;
    loop {
        bytes = bytes.saturating_add(
            (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4),
        );
        if !mipmapped || width == 1 && height == 1 {
            return bytes;
        }
        (width, height) = ((width / 2).max(1), (height / 2).max(1));
    }
}

/// Backend-agnostic LRU texture cache, bounded by entry count and by bytes.
pub struct TextureCache {
    map: HashMap<CacheKey, Entry>,
    retired: Vec<(u32, u64, usize)>,
    retired_bytes: usize,
    clock: u64,
    cap: usize,
    budget: usize,
    bytes: usize,
    bound: HashMap<GpuTexture, Option<u32>>,
    warned_stale: bool,
}

impl TextureCache {
    pub fn new() -> Self {
        Self::with_budget(DEFAULT_CACHE_CAP, DEFAULT_CACHE_BYTES)
    }

    #[cfg(test)]
    pub fn with_capacity(cap: usize) -> Self {
        Self::with_budget(cap, DEFAULT_CACHE_BYTES)
    }

    pub fn with_budget(cap: usize, budget: usize) -> Self {
        Self {
            map: HashMap::default(),
            retired: Vec::new(),
            retired_bytes: 0,
            clock: 0,
            cap,
            budget,
            bytes: 0,
            bound: HashMap::default(),
            warned_stale: false,
        }
    }

    pub fn stats(&self) -> GpuCacheStats {
        GpuCacheStats {
            textures: self.map.len(),
            bytes: self.bytes,
            retired_textures: self.retired.len(),
            retired_bytes: self.retired_bytes,
            limits: GpuCacheLimits {
                max_textures: self.cap,
                max_bytes: self.budget,
            },
        }
    }

    pub fn set_limits<B: Gpu2dBackend>(
        &mut self,
        limits: GpuCacheLimits,
        backend: &mut B,
        frame: u64,
    ) {
        self.cap = limits.max_textures;
        self.budget = limits.max_bytes;
        self.trim(backend, frame, 0, 0);
    }

    /// The shader slot for an app-made `texture`. Binding writes a descriptor, so each texture
    /// is bound once and its slot reused after that. `None` when the backend refuses it, as for a
    /// texture of another device or one already freed: the draw is skipped. The refusal is kept
    /// too, and logged once.
    pub fn bind_texture<B: Gpu2dBackend>(
        &mut self,
        texture: GpuTexture,
        backend: &mut B,
    ) -> Option<u32> {
        if let Some(&slot) = self.bound.get(&texture) {
            return slot;
        }
        if self.bound.len() >= BOUND_CAP {
            self.bound.clear();
        }
        let slot = backend.bind_texture(texture).ok();
        if slot.is_none() && !self.warned_stale {
            self.warned_stale = true;
            log::warn!("skipping a texture that is not on this renderer's device");
        }
        self.bound.insert(texture, slot);
        slot
    }

    /// Whether `pixels` at `width` by `height` has a texture.
    pub(super) fn has(&self, pixels: &Arc<[u8]>, width: u32, height: u32) -> bool {
        self.map
            .contains_key(&CacheKey::from_pixels(pixels, width, height))
    }

    /// Pins a cached texture for `frame`, so uploads this frame cannot evict it. Pin the
    /// whole working set before the first upload.
    pub(super) fn pin(&mut self, pixels: &Arc<[u8]>, width: u32, height: u32, frame: u64) {
        if let Some(entry) = self
            .map
            .get_mut(&CacheKey::from_pixels(pixels, width, height))
        {
            entry.frame = frame;
        }
    }

    /// Returns the shader slot for `pixels`, `width` and `height`. Uploads it if it is not cached,
    /// evicting unpinned LRU entries until it fits the caps.
    pub fn resolve<B: Gpu2dBackend>(
        &mut self,
        pixels: &Arc<[u8]>,
        size: (u32, u32),
        mipmapped: bool,
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<u32> {
        self.resolve_as(Role::Other, pixels, size, mipmapped, backend, frame)
    }

    /// As [`resolve`](Self::resolve), for an image draw: the backend may keep it as a tile.
    pub fn resolve_picture<B: Gpu2dBackend>(
        &mut self,
        pixels: &Arc<[u8]>,
        size: (u32, u32),
        mipmapped: bool,
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<u32> {
        self.resolve_as(Role::Picture, pixels, size, mipmapped, backend, frame)
    }

    fn resolve_as<B: Gpu2dBackend>(
        &mut self,
        role: Role,
        pixels: &Arc<[u8]>,
        (width, height): (u32, u32),
        mipmapped: bool,
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<u32> {
        let key = CacheKey::from_pixels(pixels, width, height);
        self.clock += 1;
        let clock = self.clock;
        self.free_retired(backend, frame);

        if let Some(entry) = self.map.get_mut(&key) {
            entry.last_used = clock;
            let drawn_this_frame = entry.resolved_frame == frame;
            entry.frame = frame;
            entry.resolved_frame = frame;
            if entry.mipmapped || !mipmapped {
                return Ok(entry.slot);
            }
            let plain = entry.slot;
            let plain_bytes = entry.bytes;
            // a tile moves to an array with mips, any other image to a texture with mips
            let tiled = entry.tiled
                && role == Role::Picture
                && backend.pools_mipmapped_tiles(width, height);
            entry.slot = if tiled {
                let made = backend.upload_tiles_mipmapped(&[(width, height, pixels)])?;
                made.first().copied().ok_or(AureaError::RenderingFailed)?
            } else {
                backend.upload_image_mipmapped(width, height, pixels)?
            };
            entry.mipmapped = true;
            entry.tiled = tiled;
            let grown = texture_bytes(width, height, true);
            self.bytes = self.bytes - entry.bytes + grown;
            entry.bytes = grown;
            let slot = entry.slot;
            if drawn_this_frame {
                self.retired.push((plain, frame, plain_bytes));
                self.retired_bytes = self.retired_bytes.saturating_add(plain_bytes);
            } else {
                backend.evict_image(plain);
            }
            self.trim(backend, frame, 0, 0);
            return Ok(slot);
        }

        let mask = is_mask(pixels, width, height);
        let bytes = if mask {
            pixels.len()
        } else {
            texture_bytes(width, height, mipmapped)
        };
        self.trim(backend, frame, 1, bytes);

        let tiled = !mask
            && role == Role::Picture
            && if mipmapped {
                backend.pools_mipmapped_tiles(width, height)
            } else {
                backend.pools_tiles(width, height)
            };
        let slot = if mask {
            let slots = backend.upload_masks(&[(width, height, pixels)])?;
            slots.first().copied().ok_or(AureaError::RenderingFailed)?
        } else if tiled {
            let one = [(width, height, &pixels[..])];
            let made = if mipmapped {
                backend.upload_tiles_mipmapped(&one)?
            } else {
                backend.upload_tiles(&one)?
            };
            made.first().copied().ok_or(AureaError::RenderingFailed)?
        } else if mipmapped {
            backend.upload_image_mipmapped(width, height, pixels)?
        } else {
            backend.upload_image(width, height, pixels)?
        };
        self.bytes += bytes;
        self.map.insert(
            key,
            Entry {
                slot,
                keepalive: Arc::clone(pixels),
                last_used: clock,
                frame,
                resolved_frame: frame,
                mipmapped,
                tiled,
                bytes,
            },
        );
        Ok(slot)
    }

    /// Upload the uncached images in `pending` with a backend call per kind and cache them, so
    /// the draws that follow hit. A key flagged `smooth` anywhere in `pending` gets mips, unless
    /// it is a mask. Repeats upload once.
    pub fn upload_plain<B: Gpu2dBackend>(
        &mut self,
        pending: &[PlainUpload<'_>],
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<()> {
        self.upload_as(Role::Other, pending, backend, frame)
    }

    /// As [`upload_plain`](Self::upload_plain), for image draws: the backend may keep them as
    /// tiles.
    pub fn upload_pictures<B: Gpu2dBackend>(
        &mut self,
        pending: &[PlainUpload<'_>],
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<()> {
        self.upload_as(Role::Picture, pending, backend, frame)
    }

    fn upload_as<B: Gpu2dBackend>(
        &mut self,
        role: Role,
        pending: &[PlainUpload<'_>],
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<()> {
        let smooth: HashSet<CacheKey> = pending
            .iter()
            .filter(|(_, _, smooth)| *smooth)
            .map(|&(pixels, (width, height), _)| CacheKey::from_pixels(pixels, width, height))
            .collect();
        let mut seen = HashSet::default();
        let mut fresh = Vec::new();
        for &(pixels, (width, height), _) in pending {
            let key = CacheKey::from_pixels(pixels, width, height);
            if !self.map.contains_key(&key) && seen.insert(key) {
                // one backend call per kind
                let kind = if is_mask(pixels, width, height) {
                    Kind::Mask
                } else if smooth.contains(&key) {
                    Kind::mipped(role, backend, width, height)
                } else {
                    Kind::flat(role, backend, width, height)
                };
                fresh.push(Fresh {
                    key,
                    pixels,
                    width,
                    height,
                    kind,
                });
            }
        }
        if fresh.is_empty() {
            return Ok(());
        }
        self.clock += 1;
        let clock = self.clock;
        self.free_retired(backend, frame);

        let bytes_of = |f: &Fresh<'_>| {
            if f.kind.has_mips() {
                texture_bytes(f.width, f.height, true)
            } else {
                f.pixels.len()
            }
        };
        let total: usize = fresh.iter().map(bytes_of).sum();
        self.trim(backend, frame, fresh.len(), total);
        fresh.sort_by_key(|f| f.kind);
        let mut slots = Vec::with_capacity(fresh.len());
        for kind in Kind::ALL {
            let start = slots.len();
            let run = fresh[start..].iter().take_while(|f| f.kind == kind).count();
            if run == 0 {
                continue;
            }
            let group = uploads(&fresh[start..start + run]);
            match kind.upload(backend, &group) {
                Ok(made) => slots.extend(made),
                Err(e) => {
                    for slot in slots {
                        backend.evict_image(slot);
                    }
                    return Err(e);
                }
            }
        }
        for (f, slot) in fresh.iter().zip(slots) {
            let bytes = bytes_of(f);
            self.bytes += bytes;
            self.map.insert(
                f.key,
                Entry {
                    slot,
                    keepalive: Arc::clone(f.pixels),
                    last_used: clock,
                    frame,
                    resolved_frame: frame,
                    mipmapped: f.kind.has_mips(),
                    tiled: matches!(f.kind, Kind::Tiled | Kind::TiledMipmapped),
                    bytes,
                },
            );
        }
        Ok(())
    }

    /// Releases entries whose source pixels the caller has dropped. Their `strong_count` is 1,
    /// so only the cache's keepalive is left.
    pub fn prune_dropped<B: Gpu2dBackend>(&mut self, backend: &mut B) {
        let bytes = &mut self.bytes;
        self.map.retain(|_, entry| {
            if Arc::strong_count(&entry.keepalive) == 1 {
                *bytes -= entry.bytes;
                backend.evict_image(entry.slot);
                false
            } else {
                true
            }
        });
    }

    /// Frees retired textures and trims to the caps. Runs even when the frame uploaded nothing.
    pub fn finish_frame<B: Gpu2dBackend>(&mut self, backend: &mut B, frame: u64) {
        self.free_retired(backend, frame);
        self.trim(backend, frame, 0, 0);
    }

    /// Evicts every cached and retired texture.
    #[allow(dead_code)]
    pub fn drain<B: Gpu2dBackend>(&mut self, backend: &mut B) {
        for (_, entry) in self.map.drain() {
            backend.evict_image(entry.slot);
        }
        self.bytes = 0;
        for (slot, _, _) in self.retired.drain(..) {
            backend.evict_image(slot);
        }
        self.retired_bytes = 0;
    }

    fn over_limit(&self, extra_entries: usize, extra_bytes: usize) -> bool {
        self.map
            .len()
            .saturating_add(self.retired.len())
            .saturating_add(extra_entries)
            > self.cap
            || self
                .bytes
                .saturating_add(self.retired_bytes)
                .saturating_add(extra_bytes)
                > self.budget
    }

    /// Evict least-recently-used entries not pinned by `frame` until `extra_entries` and
    /// `extra_bytes` more would fit. Stops when only pinned entries remain, so a frame may
    /// exceed the caps.
    fn trim<B: Gpu2dBackend>(
        &mut self,
        backend: &mut B,
        frame: u64,
        extra_entries: usize,
        extra_bytes: usize,
    ) {
        if !self.over_limit(extra_entries, extra_bytes) {
            return;
        }
        self.evict_unpinned(backend, frame, |cache| {
            cache.over_limit(extra_entries, extra_bytes)
        });
    }

    /// Evict every entry not pinned by `frame`, whatever the caps say. For memory pressure.
    /// Entries `frame` drew stay, so the frame last presented keeps its textures.
    pub fn trim_unpinned<B: Gpu2dBackend>(&mut self, backend: &mut B, frame: u64) {
        self.evict_unpinned(backend, frame, |_| true);
    }

    /// Evict unpinned entries, least recently used first, while `wanted` holds.
    fn evict_unpinned<B: Gpu2dBackend>(
        &mut self,
        backend: &mut B,
        frame: u64,
        wanted: impl Fn(&Self) -> bool,
    ) {
        let mut candidates: Vec<_> = self
            .map
            .iter()
            .filter(|(_, entry)| entry.frame != frame)
            .map(|(key, entry)| (*key, entry.last_used))
            .collect();
        candidates.sort_unstable_by_key(|(_, used)| *used);
        for (key, _) in candidates {
            if !wanted(self) {
                break;
            }
            if let Some(entry) = self.map.remove(&key) {
                self.bytes -= entry.bytes;
                backend.evict_image(entry.slot);
            }
        }
    }

    fn free_retired<B: Gpu2dBackend>(&mut self, backend: &mut B, frame: u64) {
        let retired_bytes = &mut self.retired_bytes;
        self.retired.retain(|&(slot, used, bytes)| {
            if used < frame {
                *retired_bytes -= bytes;
                backend.evict_image(slot);
                false
            } else {
                true
            }
        });
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::GpuFeatures;
    use crate::gpu::batch::{RectInstance, ShapeInstance};
    use crate::gpu::frame_plan::FramePlan;
    use crate::renderer::FrameOutcome;

    #[derive(Default)]
    struct Slots {
        next: u32,
        live: Vec<u32>,
        evicted: Vec<u32>,
    }

    impl Gpu2dBackend for Slots {
        fn resize(&mut self, _: u32, _: u32) -> AureaResult<()> {
            Ok(())
        }

        fn upload_image(&mut self, _: u32, _: u32, _: &[u8]) -> AureaResult<u32> {
            self.next += 1;
            self.live.push(self.next);
            Ok(self.next)
        }

        fn features(&self) -> GpuFeatures {
            GpuFeatures::ALL
        }

        fn evict_image(&mut self, slot: u32) {
            self.live.retain(|s| *s != slot);
            self.evicted.push(slot);
        }

        fn present_frame(
            &mut self,
            _: &FramePlan,
            _: &[RectInstance],
            _: &[ShapeInstance],
        ) -> AureaResult<FrameOutcome> {
            Ok(FrameOutcome::Presented)
        }
    }

    fn pixels() -> Arc<[u8]> {
        Arc::from(vec![0u8; 4])
    }

    #[test]
    fn reserving_a_texture_does_not_retire_an_undrawn_plain_mip_slot() {
        let (mut cache, mut backend) = (TextureCache::new(), Slots::default());
        let image = pixels();
        let plain = cache
            .resolve(&image, (1, 1), false, &mut backend, 1)
            .expect("plain");
        cache.pin(&image, 1, 1, 2);
        cache
            .resolve(&image, (1, 1), true, &mut backend, 2)
            .expect("mips");
        assert_eq!(backend.evicted, [plain]);
        assert!(
            cache.retired.is_empty(),
            "reservation alone does not draw the plain slot"
        );
    }

    #[test]
    fn a_frame_keeps_every_texture_it_uses() {
        let (mut cache, mut backend) = (TextureCache::with_capacity(2), Slots::default());
        let images = [pixels(), pixels(), pixels()];
        let slots: Vec<u32> = images
            .iter()
            .map(|p| {
                cache
                    .resolve(p, (1, 1), false, &mut backend, 1)
                    .expect("resolve")
            })
            .collect();
        assert!(
            backend.evicted.is_empty(),
            "nothing this frame uses is evicted"
        );
        for slot in &slots {
            assert!(backend.live.contains(slot));
        }
        assert_eq!(cache.len(), 3, "the frame runs over the capacity");
        cache.finish_frame(&mut backend, 1);
        assert!(backend.evicted.is_empty());
    }

    #[test]
    fn cache_hit_only_frames_trim_excess_older_textures() {
        let (mut cache, mut backend) = (TextureCache::with_capacity(2), Slots::default());
        let images = [pixels(), pixels(), pixels(), pixels()];
        for image in &images {
            cache
                .resolve(image, (1, 1), false, &mut backend, 1)
                .expect("resolve");
        }
        cache.finish_frame(&mut backend, 1);
        assert_eq!(cache.len(), 4);
        let kept = cache
            .resolve(&images[0], (1, 1), false, &mut backend, 2)
            .expect("cache hit");
        cache.finish_frame(&mut backend, 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(backend.next, 4, "no new uploads");
        assert_eq!(backend.evicted, [2, 3], "oldest unpinned entries leave");
        assert!(backend.live.contains(&kept));
    }

    #[test]
    fn texture_free_frames_release_retired_slots() {
        let (mut cache, mut backend) = (TextureCache::new(), Slots::default());
        let image = pixels();
        let plain = cache
            .resolve(&image, (1, 1), false, &mut backend, 1)
            .expect("plain");
        cache
            .resolve(&image, (1, 1), true, &mut backend, 1)
            .expect("mips");
        cache.finish_frame(&mut backend, 1);
        assert!(backend.live.contains(&plain));
        cache.finish_frame(&mut backend, 2);
        assert_eq!(backend.evicted, [plain]);
        assert!(cache.retired.is_empty());
    }

    #[test]
    fn a_later_frame_evicts_what_it_no_longer_uses() {
        let (mut cache, mut backend) = (TextureCache::with_capacity(2), Slots::default());
        let images = [pixels(), pixels(), pixels()];
        for p in &images {
            cache
                .resolve(p, (1, 1), false, &mut backend, 1)
                .expect("resolve");
        }
        let fresh = pixels();
        let slot = cache
            .resolve(&fresh, (1, 1), false, &mut backend, 2)
            .expect("resolve");
        assert_eq!(
            backend.evicted,
            vec![1, 2],
            "the oldest from the last frame go, until the count fits"
        );
        assert!(backend.live.contains(&slot));
    }

    #[test]
    fn changing_limits_trims_old_entries_and_counts_both_sides_of_mip_upgrades() {
        let (mut cache, mut backend) = (TextureCache::new(), Slots::default());
        let images = [pixels(), pixels(), pixels()];
        for image in &images[..2] {
            cache
                .resolve(image, (4, 4), false, &mut backend, 1)
                .expect("old frame");
        }
        cache
            .resolve(&images[2], (4, 4), false, &mut backend, 2)
            .expect("current frame");
        let limits = GpuCacheLimits {
            max_textures: 1,
            max_bytes: 64,
        };
        cache.set_limits(limits, &mut backend, 2);
        assert_eq!((cache.stats().textures, cache.stats().bytes), (1, 64));
        assert_eq!(cache.stats().limits, limits);
        assert_eq!(backend.evicted, [1, 2]);
        cache
            .resolve(&images[2], (4, 4), true, &mut backend, 2)
            .expect("upgrade");
        let stats = cache.stats();
        assert_eq!(
            (
                stats.textures,
                stats.bytes,
                stats.retired_textures,
                stats.retired_bytes
            ),
            (1, 84, 1, 64)
        );
        assert_eq!(backend.live.len(), 2, "both textures are pinned by frame 2");
        cache.finish_frame(&mut backend, 3);
        let stats = cache.stats();
        assert_eq!(
            (
                stats.textures,
                stats.bytes,
                stats.retired_textures,
                stats.retired_bytes
            ),
            (0, 0, 0, 0)
        );
        assert!(backend.live.is_empty());
    }

    #[test]
    fn a_reused_texture_is_pinned_for_its_new_frame() {
        let (mut cache, mut backend) = (TextureCache::with_capacity(2), Slots::default());
        let (a, b, c) = (pixels(), pixels(), pixels());
        cache
            .resolve(&a, (1, 1), false, &mut backend, 1)
            .expect("resolve");
        cache
            .resolve(&b, (1, 1), false, &mut backend, 1)
            .expect("resolve");
        cache
            .resolve(&a, (1, 1), false, &mut backend, 2)
            .expect("resolve");
        cache
            .resolve(&c, (1, 1), false, &mut backend, 2)
            .expect("resolve");
        assert_eq!(
            backend.evicted,
            vec![2],
            "`b` goes, not the `a` frame 2 holds"
        );
    }

    #[test]
    fn smooth_draws_get_a_mipmapped_upload_once() {
        let mut cache = TextureCache::new();
        let mut backend = Slots::default();
        let image = pixels();
        let plain = cache
            .resolve(&image, (1, 1), false, &mut backend, 1)
            .expect("resolve");
        let smooth = cache
            .resolve(&image, (1, 1), true, &mut backend, 1)
            .expect("resolve");
        assert_ne!(plain, smooth);
        assert!(
            backend.evicted.is_empty(),
            "this frame still draws the plain one"
        );
        let again = cache
            .resolve(&image, (1, 1), true, &mut backend, 2)
            .expect("resolve");
        assert_eq!(
            backend.evicted,
            vec![plain],
            "freed once the next frame starts"
        );
        let linear = cache
            .resolve(&image, (1, 1), false, &mut backend, 2)
            .expect("resolve");
        assert_eq!((again, linear), (smooth, smooth));
        assert_eq!(cache.len(), 1);
    }

    /// Takes every image as a tile, with mips or without, and says which call made each.
    #[derive(Default)]
    struct Pooling {
        flat: Slots,
        calls: Vec<&'static str>,
    }

    impl Gpu2dBackend for Pooling {
        fn resize(&mut self, _: u32, _: u32) -> AureaResult<()> {
            Ok(())
        }

        fn upload_image(&mut self, w: u32, h: u32, p: &[u8]) -> AureaResult<u32> {
            self.calls.push("image");
            self.flat.upload_image(w, h, p)
        }

        fn pools_tiles(&self, _: u32, _: u32) -> bool {
            true
        }

        fn pools_mipmapped_tiles(&self, _: u32, _: u32) -> bool {
            true
        }

        fn upload_tiles(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
            self.calls.push("tile");
            images
                .iter()
                .map(|&(w, h, p)| self.flat.upload_image(w, h, p))
                .collect()
        }

        fn upload_tiles_mipmapped(
            &mut self,
            images: &[(u32, u32, &[u8])],
        ) -> AureaResult<Vec<u32>> {
            self.calls.push("tile with mips");
            images
                .iter()
                .map(|&(w, h, p)| self.flat.upload_image(w, h, p))
                .collect()
        }

        fn features(&self) -> GpuFeatures {
            GpuFeatures::ALL
        }

        fn evict_image(&mut self, slot: u32) {
            self.flat.evict_image(slot);
        }

        fn present_frame(
            &mut self,
            _: &FramePlan,
            _: &[RectInstance],
            _: &[ShapeInstance],
        ) -> AureaResult<FrameOutcome> {
            Ok(FrameOutcome::Presented)
        }
    }

    #[test]
    fn a_tile_that_turns_smooth_stays_a_tile_with_mips() {
        let (mut cache, mut backend) = (TextureCache::new(), Pooling::default());
        let (flat, smooth) = (pixels(), pixels());
        cache
            .resolve_picture(&flat, (1, 1), false, &mut backend, 1)
            .expect("tile");
        cache
            .resolve_picture(&flat, (1, 1), true, &mut backend, 2)
            .expect("upgrade");
        cache
            .resolve_picture(&smooth, (1, 1), true, &mut backend, 2)
            .expect("new");
        cache
            .upload_pictures(&[(&pixels(), (1, 1), true)], &mut backend, 2)
            .expect("batch");
        assert_eq!(
            backend.calls,
            ["tile", "tile with mips", "tile with mips", "tile with mips"]
        );
        // not a picture draw: no layer to sample, so a texture of its own
        cache
            .resolve(&pixels(), (1, 1), true, &mut backend, 2)
            .expect("other");
        assert_eq!(backend.calls.last(), Some(&"image"));
    }

    #[test]
    fn mip_bytes_count_every_level_including_skinny_and_odd_images() {
        assert_eq!(texture_bytes(4, 4, false), 64);
        assert_eq!(texture_bytes(4, 4, true), 84);
        assert_eq!(texture_bytes(1, 1024, true), 8188);
        assert_eq!(texture_bytes(1024, 1, true), 8188);
        assert_eq!(texture_bytes(3, 5, true), 72);
        assert_eq!(texture_bytes(1, 1, true), 4);
        assert_eq!(texture_bytes(0, 100, true), 0);
        assert_eq!(texture_bytes(u32::MAX, u32::MAX, true), usize::MAX);
    }

    #[test]
    fn oversized_inserts_evict_oldest_unpinned_and_keep_pinned() {
        // Each 4x4 texture is 64 bytes, so the budget holds two.
        let (mut cache, mut backend) = (TextureCache::with_budget(16, 150), Slots::default());
        let (a, b, c, d) = (pixels(), pixels(), pixels(), pixels());
        for image in [&a, &b, &c] {
            cache
                .resolve(image, (4, 4), false, &mut backend, 1)
                .expect("resolve");
        }
        cache.finish_frame(&mut backend, 1);
        assert!(
            backend.evicted.is_empty(),
            "everything is pinned in frame 1"
        );
        assert_eq!(cache.bytes(), 192, "pinned bytes may exceed the budget");

        cache
            .resolve(&a, (4, 4), false, &mut backend, 2)
            .expect("hit pins `a`");
        cache
            .resolve(&d, (4, 4), false, &mut backend, 2)
            .expect("resolve");
        assert_eq!(
            backend.evicted,
            [2, 3],
            "`b` and `c` go, oldest first; `a` is pinned"
        );
        assert_eq!((cache.len(), cache.bytes()), (2, 128));
    }

    #[test]
    fn pruned_and_mip_upgraded_entries_keep_the_byte_count() {
        let (mut cache, mut backend) = (TextureCache::with_budget(16, 1000), Slots::default());
        let image = Arc::<[u8]>::from(vec![0u8; 64]);
        cache
            .resolve(&image, (4, 4), false, &mut backend, 1)
            .expect("plain");
        cache
            .resolve(&image, (4, 4), true, &mut backend, 2)
            .expect("mips");
        assert_eq!(cache.bytes(), 84, "the upgrade replaces the plain size");
        drop(image);
        cache.prune_dropped(&mut backend);
        assert_eq!((cache.len(), cache.bytes()), (0, 0));
    }

    #[test]
    fn trim_unpinned_keeps_the_last_frame_and_evicts_the_rest() {
        let (mut cache, mut backend) = (TextureCache::new(), Slots::default());
        let (a, b, c) = (pixels(), pixels(), pixels());
        for image in [&a, &b, &c] {
            cache
                .resolve(image, (1, 1), false, &mut backend, 1)
                .expect("resolve");
        }
        cache.finish_frame(&mut backend, 1);
        cache
            .resolve(&a, (1, 1), false, &mut backend, 2)
            .expect("hit");
        cache.finish_frame(&mut backend, 2);
        let kept = backend.live[0];

        cache.trim_unpinned(&mut backend, 2);
        assert_eq!(backend.evicted, [2, 3], "`b` and `c` are not in frame 2");
        assert_eq!((cache.len(), cache.bytes()), (1, 4));
        assert_eq!(backend.live, [kept]);

        let again = cache
            .resolve(&a, (1, 1), false, &mut backend, 3)
            .expect("still cached");
        assert_eq!(again, kept, "the kept texture is not uploaded again");
        assert_eq!(backend.next, 3);
    }

    #[test]
    fn trim_unpinned_with_nothing_pinned_empties_the_cache() {
        let (mut cache, mut backend) = (TextureCache::new(), Slots::default());
        let image = pixels();
        cache
            .resolve(&image, (1, 1), false, &mut backend, 1)
            .expect("resolve");
        cache.finish_frame(&mut backend, 1);
        cache.trim_unpinned(&mut backend, 5);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
        assert_eq!(backend.evicted, [1]);
    }
}
