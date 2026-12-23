//! Images and the coverage masks text is drawn from.

pub mod downsample;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Deref;
use core::sync::atomic::{AtomicU8, Ordering};

use self::downsample::{area_downsample, validate};
use crate::geometry::size::Size;
use crate::id;

const UNKNOWN: u8 = 0;
const OPAQUE: u8 = 1;
const TRANSLUCENT: u8 = 2;

/// A downsample that failed. A size is 0 or the target is bigger than the source, the source
/// data is shorter than its size, or the memory for the result could not be reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownsampleError;

/// How an image is filtered when drawn at a size other than its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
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

/// RGBA8 pixel bytes, shared by every clone of an image, with what is known about them. The
/// opacity answer lives with the bytes: clones read what their source learned, and new bytes
/// start unknown.
#[derive(Debug)]
pub struct Pixels {
    bytes: Arc<[u8]>,
    opaque: AtomicU8,
}

impl Pixels {
    fn new(bytes: Arc<[u8]>) -> Self {
        Self {
            bytes,
            opaque: AtomicU8::new(UNKNOWN),
        }
    }

    /// The shared byte buffer, for caches keyed by the buffer's identity.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use aurea_raster::image::Image;
    ///
    /// let image = Image::new(1, 1, vec![1, 2, 3, 4]);
    /// let copy = image.clone();
    /// assert!(Arc::ptr_eq(image.data.shared_bytes(), copy.data.shared_bytes()));
    /// ```
    pub fn shared_bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }

    fn opacity(&self) -> Option<bool> {
        match self.opaque.load(Ordering::Relaxed) {
            OPAQUE => Some(true),
            TRANSLUCENT => Some(false),
            _ => None,
        }
    }

    fn record(&self, opaque: bool) {
        let state = if opaque { OPAQUE } else { TRANSLUCENT };
        self.opaque.store(state, Ordering::Relaxed);
    }
}

impl Deref for Pixels {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl From<Vec<u8>> for Pixels {
    fn from(bytes: Vec<u8>) -> Self {
        Self::new(bytes.into())
    }
}

impl From<Arc<[u8]>> for Pixels {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self::new(bytes)
    }
}

/// An RGBA8 picture for drawing. Clones share the pixel bytes.
///
/// ```
/// use aurea_raster::image::Image;
///
/// // a red pixel and a half-transparent blue one
/// let image = Image::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]);
/// let small = image.downsampled_to((1, 1)).unwrap();
/// assert_eq!((small.width, small.height), (1, 1));
/// ```
#[derive(Debug, Clone)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA8 pixel data, shared by clones.
    pub data: Arc<Pixels>,
    id: u64,
}

impl Image {
    /// An image of `width` by `height` pixels from `data`. Four bytes a pixel, red, green,
    /// blue, alpha, rows from the top.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Self {
        Self::from_shared(width, height, data.into())
    }

    /// As [`Image::new`], with bytes that are already shared. No copy is made.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use aurea_raster::image::Image;
    ///
    /// let bytes: Arc<[u8]> = vec![0, 0, 0, 255].into();
    /// let image = Image::from_shared(1, 1, bytes.clone());
    /// assert!(Arc::ptr_eq(image.data.shared_bytes(), &bytes));
    /// ```
    pub fn from_shared(width: u32, height: u32, data: Arc<[u8]>) -> Self {
        Self {
            width,
            height,
            data: Arc::new(Pixels::new(data)),
            id: id::next(),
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
    pub fn downsampled_to(&self, size: impl Into<Size<u32>>) -> Result<Self, DownsampleError> {
        let Size { width, height } = size.into();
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

    /// Old name of [`downsampled_to`](Self::downsampled_to).
    #[deprecated(since = "0.2.0", note = "use `downsampled_to`")]
    pub fn downsampled(&self, width: u32, height: u32) -> Result<Self, DownsampleError> {
        self.downsampled_to((width, height))
    }

    /// Records whether every pixel is at full alpha, so the first [`Image::is_opaque`] call skips
    /// the scan. A wrong `true` hides what is drawn under the image's see-through pixels.
    ///
    /// ```
    /// use aurea_raster::image::Image;
    ///
    /// let image = Image::new(1, 1, vec![10, 20, 30, 255]).opaque(true);
    /// assert!(image.is_opaque());
    /// ```
    #[must_use]
    pub fn opaque(self, opaque: bool) -> Self {
        self.data.record(opaque);
        self
    }

    /// Old name of [`opaque`](Self::opaque).
    #[deprecated(since = "0.2.0", note = "use `opaque`")]
    #[must_use]
    pub fn with_opaque(self, opaque: bool) -> Self {
        self.opaque(opaque)
    }

    /// Whether the data covers every pixel at full alpha. Read once per pixel buffer and kept,
    /// or taken from [`opaque`](Self::opaque), so renderers can skip what an opaque
    /// image hides.
    pub fn is_opaque(&self) -> bool {
        let fits = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4))
            .is_some_and(|len| len > 0 && self.data.len() >= len);
        if !fits {
            return false;
        }
        if let Some(opaque) = self.data.opacity() {
            return opaque;
        }
        let opaque = self.data.iter().skip(3).step_by(4).all(|&a| a == 255);
        self.data.record(opaque);
        opaque
    }
}

/// Subpixel (LCD/ClearType-style) text coverage mask.
///
/// Draw it with the functions in [`crate::raster::glyph`].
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
    /// A mask of `size` pixels, three coverage bytes each, with a new identity for caches. A
    /// mask with fewer bytes than its size draws nothing.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use aurea_raster::image::GlyphMask;
    ///
    /// let coverage: Arc<[u8]> = vec![255; 3].into();
    /// let mask = GlyphMask::new((1, 1), coverage.clone());
    /// // each mask its own, for caches
    /// assert_ne!(mask.id(), GlyphMask::new((1, 1), coverage).id());
    /// ```
    pub fn new(size: impl Into<Size<u32>>, coverage: Arc<[u8]>) -> Self {
        let Size { width, height } = size.into();
        Self {
            width,
            height,
            coverage,
            id: id::next(),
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
        let small = source.downsampled_to((1, 1)).unwrap();
        assert_eq!(&small.data[..], [128, 0, 128, 170]);
        let clear = Image::new(2, 2, vec![0; 16])
            .downsampled_to((1, 1))
            .unwrap();
        assert_eq!(&clear.data[..], [0; 4]);
        let opaque = Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        assert_eq!(
            &opaque.downsampled_to((1, 1)).unwrap().data[..],
            [128, 128, 128, 255]
        );
        assert_eq!(
            &opaque.downsampled_to((2, 1)).unwrap().data[..],
            [128, 0, 128, 255, 128, 255, 128, 255]
        );
    }

    #[test]
    fn downsampling_reuses_identity_and_rejects_invalid_dimensions_or_data() {
        let source = Image::new(2, 1, vec![255; 8]);
        let same = source.downsampled_to((2, 1)).unwrap();
        assert!(Arc::ptr_eq(&source.data, &same.data));
        assert_eq!(source.id(), same.id());
        assert!(source.downsampled_to((0, 1)).is_err());
        assert!(source.downsampled_to((3, 1)).is_err());
        assert!(Image::new(3, 1, vec![0; 8]).downsampled_to((1, 1)).is_err());
        assert!(
            Image::new(u32::MAX, u32::MAX, Vec::new())
                .downsampled_to((1, 1))
                .is_err()
        );
    }

    #[test]
    fn opacity_follows_the_pixel_data() {
        let mut image = Image::new(2, 1, vec![9, 9, 9, 255, 1, 2, 3, 255]);
        assert!(image.is_opaque());
        assert!(image.clone().is_opaque());
        image.data = Arc::new(vec![9, 9, 9, 255, 1, 2, 3, 254].into());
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
            see_through.clone().opaque(true).is_opaque(),
            "taken on trust"
        );
        let solid = Image::new(1, 1, vec![0, 0, 0, 255]);
        assert!(!solid.opaque(false).is_opaque());
        assert!(
            !Image::new(2, 2, vec![255; 4]).opaque(true).is_opaque(),
            "short data"
        );
        let mut hinted = Image::new(1, 1, vec![0, 0, 0, 255]).opaque(true);
        hinted.data = Arc::new(vec![0, 0, 0, 7].into());
        assert!(!hinted.is_opaque(), "new data is read again");
    }
}
