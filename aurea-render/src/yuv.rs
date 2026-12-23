//! Pictures in YUV 4:2:0, as video decoders give them.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::iter::repeat_n;

use aurea_foundation::sync::{Mutex, PoisonError};
use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::geometry::size::Size;
use aurea_raster::id;
use aurea_raster::image::Image;
use aurea_video::Frame;

/// A picture in YUV 4:2:0, drawn with [`DrawingContext::draw_yuv`]. ZenGPU converts it to RGB as it
/// draws; for the other renderers it is converted to an [`Image`] once. Clones share both.
///
/// [`DrawingContext::draw_yuv`]: crate::DrawingContext::draw_yuv
#[derive(Clone)]
pub struct YuvImage {
    frame: Frame,
    converted: Arc<Mutex<Option<Image>>>,
    id: u64,
}

impl Debug for YuvImage {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("YuvImage")
            .field("size", &self.size())
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl From<Frame> for YuvImage {
    fn from(frame: Frame) -> Self {
        Self {
            frame,
            converted: Arc::default(),
            id: id::next(),
        }
    }
}

impl YuvImage {
    /// A picture of `size` from its planes: `y` with a sample for each pixel, `u` and `v` with one
    /// for each two by two, sides rounded up. The strides are the bytes from one row to the next,
    /// in `y` and in the other two. Samples are BT.601, 16 to 235, as in most video.
    ///
    /// Fails when a side is 0 or a plane is too short.
    ///
    /// ```
    /// use aurea_render::YuvImage;
    ///
    /// let grey = YuvImage::from_planes((3, 2), [vec![126; 8], vec![128; 2], vec![128; 2]], (4, 2))?;
    /// assert_eq!(grey.image()?.data[..4], [128, 128, 128, 255]);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn from_planes(
        size: impl Into<Size<u32>>,
        planes: [Vec<u8>; 3],
        strides: (usize, usize),
    ) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        Frame::from_planes((width, height), planes, strides)
            .map(Self::from)
            .map_err(|_| AureaError::ElementOperationFailed)
    }

    /// Width and height in pixels.
    pub fn size(&self) -> Size<u32> {
        Size::new(self.frame.width(), self.frame.height())
    }

    /// The picture as RGBA. The first call converts it, and later ones give the same image.
    pub fn image(&self) -> AureaResult<Image> {
        let mut converted = self
            .converted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(image) = &*converted {
            return Ok(image.clone());
        }
        let mut pixels: Arc<[u8]> = repeat_n(0, self.frame.rgba_len()).collect();
        // new, so not shared yet
        Arc::get_mut(&mut pixels)
            .and_then(|pixels| self.frame.write_rgba(pixels).ok())
            .ok_or(AureaError::ElementOperationFailed)?;
        let size = self.size();
        let image = Image::from_shared(size.width, size.height, pixels).opaque(true);
        *converted = Some(image.clone());
        Ok(image)
    }

    /// Whether it was converted to RGBA, as a renderer that cannot draw YUV does.
    pub fn is_converted(&self) -> bool {
        let converted = self
            .converted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        converted.is_some()
    }

    /// Identity of the picture; stable across clones.
    pub fn id(&self) -> u64 {
        self.id
    }

    #[cfg(feature = "zengpu")]
    pub(crate) fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Whether another clone is held.
    pub(crate) fn is_shared(&self) -> bool {
        Arc::strong_count(&self.converted) > 1
    }
}
