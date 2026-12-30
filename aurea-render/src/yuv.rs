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
#[cfg(feature = "zengpu")]
use aurea_video::{Error, gpu};
use aurea_video::{Frame, Picture, YuvColors};

/// A picture in YUV 4:2:0, drawn with [`DrawingContext::draw_yuv`]. ZenGPU converts it to RGB as it
/// draws; for the other renderers it is converted to an [`Image`] once. Clones share both.
///
/// [`DrawingContext::draw_yuv`]: crate::DrawingContext::draw_yuv
#[derive(Clone)]
pub struct YuvImage {
    samples: Samples,
    converted: Arc<Mutex<Converted>>,
    id: u64,
}

/// Where the samples are.
#[derive(Clone)]
enum Samples {
    Memory(Frame),
    /// Decoded there, and read back only for a renderer that is not on that device.
    #[cfg(feature = "zengpu")]
    Gpu(gpu::Picture),
}

#[derive(Default)]
struct Converted {
    image: Option<Image>,
    /// Whether a renderer took it.
    drawn: bool,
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
        Self::new(Samples::Memory(frame))
    }
}

impl TryFrom<Picture> for YuvImage {
    type Error = AureaError;

    /// Fails for a picture that is in a place this version does not draw from.
    fn try_from(picture: Picture) -> AureaResult<Self> {
        match picture {
            Picture::Frame(frame) => Ok(frame.into()),
            #[cfg(feature = "zengpu")]
            Picture::Gpu(picture) => Ok(Self::new(Samples::Gpu(picture))),
            _ => Err(AureaError::ElementOperationFailed),
        }
    }
}

impl YuvImage {
    fn new(samples: Samples) -> Self {
        Self {
            samples,
            converted: Arc::default(),
            id: id::next(),
        }
    }

    /// A picture of `size` from its planes: `y` with a sample for each pixel, `u` and `v` with one
    /// for each two by two, sides rounded up. The strides are the bytes from one row to the next,
    /// in `y` and in the other two. [`with_colors`](Self::with_colors) tells how samples give
    /// colours, else they are BT.601 in the limited range.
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

    /// As [`from_planes`](Self::from_planes), with samples of 10 bits as P010 has them: two bytes
    /// each, the low one first, and the bits are the highest of the 16.
    pub fn from_deep_planes(
        size: impl Into<Size<u32>>,
        planes: [Vec<u8>; 3],
        strides: (usize, usize),
    ) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        Frame::from_deep_planes((width, height), planes, strides)
            .map(Self::from)
            .map_err(|_| AureaError::ElementOperationFailed)
    }

    /// Width and height in pixels.
    pub fn size(&self) -> Size<u32> {
        match &self.samples {
            Samples::Memory(frame) => Size::new(frame.width(), frame.height()),
            #[cfg(feature = "zengpu")]
            Samples::Gpu(picture) => Size::new(picture.width(), picture.height()),
        }
    }

    /// The picture with its samples taken as `colors`. One a GPU decoded keeps its own.
    #[must_use]
    pub fn with_colors(self, colors: YuvColors) -> Self {
        match self.samples {
            Samples::Memory(frame) => frame.with_colors(colors).into(),
            #[cfg(feature = "zengpu")]
            Samples::Gpu(_) => self,
        }
    }

    /// How its samples give colours.
    pub fn colors(&self) -> YuvColors {
        match &self.samples {
            Samples::Memory(frame) => frame.colors(),
            #[cfg(feature = "zengpu")]
            Samples::Gpu(picture) => picture.colors(),
        }
    }

    /// Whether its samples have two bytes.
    pub(crate) fn is_deep(&self) -> bool {
        match &self.samples {
            Samples::Memory(frame) => frame.is_deep(),
            #[cfg(feature = "zengpu")]
            Samples::Gpu(picture) => picture.is_deep(),
        }
    }

    /// Its samples in memory, read back from the GPU when they are there.
    pub(crate) fn frame(&self) -> AureaResult<Frame> {
        match &self.samples {
            Samples::Memory(frame) => Ok(frame.clone()),
            #[cfg(feature = "zengpu")]
            Samples::Gpu(picture) => picture.frame().map_err(|error| match error {
                Error::DeviceLost => AureaError::DeviceLost,
                _ => AureaError::RenderingFailed,
            }),
        }
    }

    #[cfg(feature = "zengpu")]
    pub(crate) fn gpu_picture(&self) -> Option<&gpu::Picture> {
        match &self.samples {
            Samples::Memory(_) => None,
            Samples::Gpu(picture) => Some(picture),
        }
    }

    /// The picture as RGBA. The first call converts it, and later ones give the same image.
    pub fn image(&self) -> AureaResult<Image> {
        let mut converted = self
            .converted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(image) = &converted.image {
            return Ok(image.clone());
        }
        let frame = self.frame()?;
        let mut pixels: Arc<[u8]> = repeat_n(0, frame.rgba_len()).collect();
        // new, so not shared yet
        Arc::get_mut(&mut pixels)
            .and_then(|pixels| frame.write_rgba(pixels).ok())
            .ok_or(AureaError::ElementOperationFailed)?;
        let size = self.size();
        let image = Image::from_shared((size.width, size.height), pixels).opaque(true);
        converted.image = Some(image.clone());
        Ok(image)
    }

    /// As [`image`](Self::image), for a renderer that draws it.
    pub(crate) fn image_to_draw(&self) -> AureaResult<Image> {
        let image = self.image()?;
        let mut converted = self
            .converted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        converted.drawn = true;
        Ok(image)
    }

    /// Whether a renderer that cannot draw YUV drew it as RGBA. A player then has the next ones
    /// converted ahead, with [`image`](Self::image).
    pub fn is_drawn_as_image(&self) -> bool {
        let converted = self
            .converted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        converted.drawn
    }

    /// Identity of the picture; stable across clones.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether another clone is held.
    pub(crate) fn is_shared(&self) -> bool {
        Arc::strong_count(&self.converted) > 1
    }
}
