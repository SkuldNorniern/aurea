//! A decoded picture: a luma plane and two chroma planes of half the size.

use crate::{Error, YuvColors, rgba};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The samples of a picture, both sides rounded up to whole macroblocks of 16.
#[derive(Debug)]
pub(crate) struct Planes {
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub y_stride: usize,
    pub uv_stride: usize,
}

impl Planes {
    pub fn new(mb_cols: usize, mb_rows: usize) -> Result<Self, Error> {
        let (y_stride, uv_stride) = (mb_cols * 16, mb_cols * 8);
        Ok(Self {
            y: zeroed(y_stride * mb_rows * 16)?,
            u: zeroed(uv_stride * mb_rows * 8)?,
            v: zeroed(uv_stride * mb_rows * 8)?,
            y_stride,
            uv_stride,
        })
    }
}

fn zeroed(len: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    out.resize(len, 0);
    Ok(out)
}

/// One plane of a [`Frame`]: rows of samples, `stride` bytes apart, top row first.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Plane<'a> {
    /// The samples, with whatever lies between the rows.
    pub data: &'a [u8],
    /// Bytes from one row to the next, at least the plane's width.
    pub stride: usize,
}

/// A decoded picture in YUV 4:2:0, eight bits a sample. Clones share the samples.
#[derive(Clone, Debug)]
pub struct Frame {
    pub(crate) planes: Arc<Planes>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) colors: YuvColors,
}

impl Frame {
    /// A picture from planes of the caller's own, such as another decoder's: `y`, `u` and `v`,
    /// with the bytes from one row to the next in `y`, then in the other two. `y` has a sample for
    /// each pixel, `u` and `v` one for each two by two, sides rounded up.
    ///
    /// [`Error::Damaged`] when a side is 0, a row is longer than its stride, or a plane has fewer
    /// than all its rows, the last of which can end with its samples.
    pub fn from_planes(
        (width, height): (u32, u32),
        [y, u, v]: [Vec<u8>; 3],
        (y_stride, uv_stride): (usize, usize),
    ) -> Result<Self, Error> {
        let holds = |plane: &[u8], stride: usize, width: u32, height: u32| {
            let (width, height) = (width as usize, height as usize);
            // the last row can end with its samples
            let needed = height
                .checked_sub(1)
                .and_then(|rows| rows.checked_mul(stride)?.checked_add(width));
            width > 0 && stride >= width && needed.is_some_and(|needed| plane.len() >= needed)
        };
        let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
        let whole = holds(&y, y_stride, width, height)
            && holds(&u, uv_stride, half_width, half_height)
            && holds(&v, uv_stride, half_width, half_height);
        if !whole {
            return Err(Error::Damaged);
        }
        let planes = Arc::new(Planes {
            y,
            u,
            v,
            y_stride,
            uv_stride,
        });
        Ok(Self {
            planes,
            width,
            height,
            colors: YuvColors::default(),
        })
    }

    /// The picture with its samples taken as `colors`.
    pub fn with_colors(self, colors: YuvColors) -> Self {
        Self { colors, ..self }
    }

    /// How its samples give colours.
    pub fn colors(&self) -> YuvColors {
        self.colors
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Luma, one sample a pixel.
    pub fn y(&self) -> Plane<'_> {
        Plane {
            data: &self.planes.y,
            stride: self.planes.y_stride,
        }
    }

    /// Blue chroma, one sample for each two by two pixels.
    pub fn u(&self) -> Plane<'_> {
        Plane {
            data: &self.planes.u,
            stride: self.planes.uv_stride,
        }
    }

    /// Red chroma, one sample for each two by two pixels.
    pub fn v(&self) -> Plane<'_> {
        Plane {
            data: &self.planes.v,
            stride: self.planes.uv_stride,
        }
    }

    /// Converts the picture to RGBA8, opaque, replacing what `pixels` holds and reusing
    /// its allocation when it is large enough.
    pub fn to_rgba(&self, pixels: &mut Vec<u8>) -> Result<(), Error> {
        let len = self.rgba_len();
        pixels.truncate(len);
        pixels
            .try_reserve_exact(len - pixels.len())
            .map_err(|_| Error::TooLarge)?;
        pixels.resize(len, 0);
        self.write_rgba(pixels)
    }

    /// As [`to_rgba`](Self::to_rgba), into the first [`rgba_len`](Self::rgba_len) bytes of
    /// `pixels`. [`Error::TooLarge`] when it has fewer.
    pub fn write_rgba(&self, pixels: &mut [u8]) -> Result<(), Error> {
        let pixels = pixels.get_mut(..self.rgba_len()).ok_or(Error::TooLarge)?;
        let (width, height) = (self.width as usize, self.height as usize);
        rgba::convert(&self.planes, self.colors, (width, height), pixels);
        Ok(())
    }

    /// The bytes of the picture as RGBA8.
    pub fn rgba_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}
