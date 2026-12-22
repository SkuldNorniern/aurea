//! Pixels to draw: image sets and GPU textures, over the CPU image types of `aurea-raster`.

#[cfg(feature = "zengpu")]
use aurea_raster::geometry::size::Size;
pub use aurea_raster::image::{GlyphMask, Image, Sampling};

use alloc::vec::Vec;
use aurea_foundation::{AureaError, AureaResult};
use aurea_image::{Format, Limits, decode, sniff};
#[cfg(feature = "zengpu")]
use zengpu::TextureHandle;

/// One picture at several sizes, for art that should stay on the pixel grid.
///
/// ```
/// use aurea_render::{Image, ImageSet};
///
/// let square = |side: u32| Image::new(side, side, vec![0; (side * side * 4) as usize]);
/// let set = ImageSet::new(vec![square(64), square(16), square(32)]);
/// assert_eq!(set.nearest(20).map(|image| image.width), Some(32));
/// assert_eq!(set.nearest(100).map(|image| image.width), Some(64));
/// ```
#[derive(Clone, Debug, Default)]
pub struct ImageSet {
    /// Sorted by their longer side, smallest first.
    images: Vec<Image>,
}

impl ImageSet {
    /// A set of `images`, in any order. They are sorted by their larger side.
    pub fn new(mut images: Vec<Image>) -> Self {
        images.sort_by_key(|image| image.width.max(image.height));
        Self { images }
    }

    /// A set from PNG files, one image each. `max_bytes` limits every file and its decoded pixels.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when a file is not a PNG, is damaged or is over the
    /// limit.
    pub fn from_pngs(pngs: &[&[u8]], max_bytes: usize) -> AureaResult<Self> {
        let limits = Limits::default()
            .max_bytes(max_bytes)
            .max_side(u32::MAX)
            .max_pixels(u64::try_from(max_bytes / 4).unwrap_or(u64::MAX));
        let mut images = Vec::with_capacity(pngs.len());
        for bytes in pngs {
            if sniff(bytes) != Some(Format::Png) {
                return Err(AureaError::ElementOperationFailed);
            }
            let decoded = decode(bytes, &limits).map_err(|_| AureaError::ElementOperationFailed)?;
            images.push(Image::new(decoded.width, decoded.height, decoded.pixels));
        }
        Ok(Self::new(images))
    }

    /// The images, smallest first.
    pub fn images(&self) -> &[Image] {
        &self.images
    }

    /// The smallest image at least `pixels` across, or the largest if none is that big: scaled
    /// down it stays sharp, where scaled up it would not.
    pub fn nearest(&self, pixels: u32) -> Option<&Image> {
        self.images
            .iter()
            .find(|image| image.width.max(image.height) >= pixels)
            .or_else(|| self.images.last())
    }
}

/// A texture the app made on the renderer's GPU device, drawn with
/// [`DrawingContext::draw_texture`](crate::DrawingContext::draw_texture).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct GpuTexture {
    #[cfg(feature = "zengpu")]
    pub(crate) handle: TextureHandle,
    /// Slot index in the texture table.
    pub index: u32,
    /// Slot generation, to catch reuse.
    pub generation: u32,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
}

#[cfg(feature = "zengpu")]
impl GpuTexture {
    /// A ZenGPU texture of `size` texels.
    pub fn from_zengpu(texture: TextureHandle, size: impl Into<Size<u32>>) -> Self {
        let Size { width, height } = size.into();
        Self {
            handle: texture,
            index: texture.index(),
            generation: texture.generation(),
            width,
            height,
        }
    }

    /// The ZenGPU handle back.
    pub fn zengpu(self) -> TextureHandle {
        self.handle
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(all(test, feature = "zengpu"))]
    mod gpu {
        use super::*;

        #[test]
        fn gpu_texture_preserves_the_complete_backend_handle() {
            use zengpu::{SlotMap, marker::Texture};
            let mut first = SlotMap::<Texture, ()>::new();
            let mut second = SlotMap::<Texture, ()>::new();
            for handle in [first.insert(()), second.insert(())] {
                let wrapped = GpuTexture::from_zengpu(handle, (4, 4));
                assert_eq!(wrapped.zengpu(), handle);
                assert_eq!(wrapped.index, handle.index());
                assert_eq!(wrapped.generation, handle.generation());
            }
        }
    }

    #[test]
    fn a_set_picks_the_smallest_big_enough() {
        let square = |side: u32| Image::new(side, side, vec![0; (side * side * 4) as usize]);
        let set = ImageSet::new(vec![square(48), square(16), square(256), square(32)]);
        let width = |pixels| set.nearest(pixels).map(|image| image.width);
        assert_eq!(width(16), Some(16));
        assert_eq!(width(17), Some(32));
        assert_eq!(width(24), Some(32));
        assert_eq!(
            width(1024),
            Some(256),
            "the largest when none is big enough"
        );
        assert_eq!(
            ImageSet::default().nearest(16).map(|image| image.width),
            None
        );
    }
}
