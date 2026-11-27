//! Images and the coverage masks text is drawn from.

pub mod downsample;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

use self::downsample::{area_downsample, validate};

const UNKNOWN: u8 = 0;
const OPAQUE: u8 = 1;
const TRANSLUCENT: u8 = 2;

/// A downsample request that the source or target size, or the buffer, cannot satisfy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownsampleError;

/// How an image is filtered when drawn at a size other than its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Sampling {
    /// Blends the nearest four pixels: smooth when enlarged, but shrinking far below the image's
    /// size skips pixels.
    #[default]
    Linear,
    /// The nearest pixel, for hard pixel edges in a zoomed-in editor.
    Nearest,
    /// [`Linear`](Self::Linear) when enlarging; when shrinking, every pixel a destination pixel
    /// covers is averaged, for clean zoomed-out views.
    Smooth,
}

/// Image for rendering.
#[derive(Debug, Clone)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA8 pixel data.
    pub data: Arc<[u8]>,
    id: u64,
    /// Whether every pixel is at full alpha, once known, for the data at one address.
    opaque: OpaqueCache,
}

impl Image {
    /// An image of `width` by `height` RGBA8 pixels.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Self {
        Self::from_shared(width, height, data.into())
    }

    /// An image of `width` by `height` RGBA8 pixels in a buffer that is already shared, so no
    /// copy is made.
    pub fn from_shared(width: u32, height: u32, data: Arc<[u8]>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            width,
            height,
            data,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            opaque: OpaqueCache::unknown(),
        }
    }

    /// Identity of the pixel data; stable across clones.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Builds a smaller RGBA8 image with an alpha-aware area average. Transparent texels do not
    /// darken visible colours. A same-size request shares the original data.
    ///
    /// Rejects zero dimensions, enlargement, and short source data. Output is never larger than
    /// the source. Pixel and weight buffers use fallible reservations.
    pub fn downsampled(&self, width: u32, height: u32) -> Result<Self, DownsampleError> {
        let source_size = (self.width, self.height);
        let target_size = (width, height);
        validate(&self.data, source_size, target_size)?;
        if source_size == target_size {
            return Ok(self.clone());
        }
        Ok(Self::new(
            width,
            height,
            area_downsample(&self.data, source_size, target_size)?,
        ))
    }

    /// Says whether every pixel is at full alpha, for a maker that already knows (a tile from a
    /// worker, say), so the first draw doesn't read the whole image to find out. A wrong `true`
    /// hides what is drawn under the image's see-through pixels.
    #[must_use]
    pub fn with_opaque(mut self, opaque: bool) -> Self {
        self.opaque = OpaqueCache::known(self.data.as_ptr() as usize, opaque);
        self
    }

    /// Whether the data covers every pixel at full alpha. Read once and kept, or taken from
    /// [`with_opaque`](Self::with_opaque), so renderers can skip what an opaque image hides.
    pub fn is_opaque(&self) -> bool {
        let fits = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4))
            .is_some_and(|len| len > 0 && self.data.len() >= len);
        if !fits {
            return false;
        }
        let at = self.data.as_ptr() as usize;
        match self.opaque.state_for(at) {
            Some(opaque) => opaque,
            None => {
                let opaque = self.data.iter().skip(3).step_by(4).all(|&a| a == 255);
                self.opaque.record(at, opaque);
                opaque
            }
        }
    }
}

/// What is known about one image's pixel data: the address it was learned from, and whether
/// every pixel is opaque. Each image owns its cache, so a clone that replaces `data` never reads
/// the answer for the old pixels.
#[derive(Debug)]
struct OpaqueCache {
    at: AtomicUsize,
    state: AtomicU8,
}

impl OpaqueCache {
    fn unknown() -> Self {
        Self {
            at: AtomicUsize::new(0),
            state: AtomicU8::new(UNKNOWN),
        }
    }

    fn known(at: usize, opaque: bool) -> Self {
        let cache = Self::unknown();
        cache.record(at, opaque);
        cache
    }

    fn state_for(&self, at: usize) -> Option<bool> {
        if self.at.load(Ordering::Acquire) != at {
            return None;
        }
        match self.state.load(Ordering::Relaxed) {
            OPAQUE => Some(true),
            TRANSLUCENT => Some(false),
            _ => None,
        }
    }

    fn record(&self, at: usize, opaque: bool) {
        self.state
            .store(if opaque { OPAQUE } else { TRANSLUCENT }, Ordering::Relaxed);
        self.at.store(at, Ordering::Release);
    }
}

impl Clone for OpaqueCache {
    fn clone(&self) -> Self {
        Self {
            at: AtomicUsize::new(self.at.load(Ordering::Acquire)),
            state: AtomicU8::new(self.state.load(Ordering::Relaxed)),
        }
    }
}

/// Subpixel (LCD/ClearType-style) text coverage mask.
#[derive(Debug, Clone)]
pub struct GlyphMask {
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
    /// Per-pixel subpixel coverage, 3 bytes/pixel in R, G, B stripe order.
    pub coverage: Arc<[u8]>,
    id: u64,
}

impl GlyphMask {
    /// Builds a mask and assigns it a fresh identity.
    pub fn new(width: u32, height: u32, coverage: Arc<[u8]>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            width,
            height,
            coverage,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Identity of the coverage bytes; stable across clones.
    pub fn id(&self) -> u64 {
        self.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn worker_downsampling_preserves_alpha_and_averages_odd_edges() {
        let source = Image::new(3, 1, vec![255, 0, 0, 255, 255, 255, 255, 0, 0, 0, 255, 255]);
        let small = source.downsampled(1, 1).unwrap();
        assert_eq!(&*small.data, [128, 0, 128, 170]);
        let clear = Image::new(2, 2, vec![0; 16]).downsampled(1, 1).unwrap();
        assert_eq!(&*clear.data, [0; 4]);
        let opaque = Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        assert_eq!(
            &*opaque.downsampled(1, 1).unwrap().data,
            [128, 128, 128, 255]
        );
        assert_eq!(
            &*opaque.downsampled(2, 1).unwrap().data,
            [128, 0, 128, 255, 128, 255, 128, 255]
        );
    }

    #[test]
    fn downsampling_reuses_identity_and_rejects_invalid_dimensions_or_data() {
        let source = Image::new(2, 1, vec![255; 8]);
        let same = source.downsampled(2, 1).unwrap();
        assert!(Arc::ptr_eq(&source.data, &same.data));
        assert_eq!(source.id(), same.id());
        assert!(source.downsampled(0, 1).is_err());
        assert!(source.downsampled(3, 1).is_err());
        assert!(Image::new(3, 1, vec![0; 8]).downsampled(1, 1).is_err());
        assert!(
            Image::new(u32::MAX, u32::MAX, Vec::new())
                .downsampled(1, 1)
                .is_err()
        );
    }

    #[test]
    fn opacity_follows_the_pixel_data() {
        let mut image = Image::new(2, 1, vec![9, 9, 9, 255, 1, 2, 3, 255]);
        assert!(image.is_opaque());
        assert!(image.clone().is_opaque());
        image.data = vec![9, 9, 9, 255, 1, 2, 3, 254].into();
        assert!(!image.is_opaque(), "new data is read again");
        assert!(
            !Image::new(2, 2, vec![255; 8]).is_opaque(),
            "short data covers nothing"
        );
        assert!(!Image::new(0, 0, Vec::new()).is_opaque());
    }

    #[test]
    fn a_hint_replaces_the_scan_but_not_the_size_check() {
        let see_through = Image::new(1, 1, vec![0, 0, 0, 0]);
        assert!(
            see_through.clone().with_opaque(true).is_opaque(),
            "taken on trust"
        );
        let solid = Image::new(1, 1, vec![0, 0, 0, 255]);
        assert!(!solid.with_opaque(false).is_opaque());
        assert!(
            !Image::new(2, 2, vec![255; 4]).with_opaque(true).is_opaque(),
            "short data"
        );
        let mut hinted = Image::new(1, 1, vec![0, 0, 0, 255]).with_opaque(true);
        hinted.data = vec![0, 0, 0, 7].into();
        assert!(!hinted.is_opaque(), "new data is read again");
    }

    #[test]
    fn glyph_mask_ids_are_unique_and_survive_cloning() {
        let a = GlyphMask::new(1, 1, vec![1, 2, 3].into());
        let b = GlyphMask::new(1, 1, vec![1, 2, 3].into());
        assert_ne!(a.id(), b.id());
        assert_eq!(a.id(), a.clone().id());
    }
}
