//! A decoded picture: a luma plane and two chroma planes of half the size.

use crate::av1::Still;
use crate::common::picture::zeroed;
use crate::{Error, YuvColors, YuvTransfer, rgba};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The samples of a picture, both sides rounded up to whole blocks.
#[derive(Debug)]
pub(crate) struct Planes<S = u8> {
    pub y: Vec<S>,
    pub u: Vec<S>,
    pub v: Vec<S>,
    pub y_stride: usize,
    pub uv_stride: usize,
    /// Whether a sample has two bytes.
    pub deep: bool,
}

impl Planes {
    /// Of 4:2:0, for macroblocks of 16.
    pub fn new(mb_cols: usize, mb_rows: usize) -> Result<Self, Error> {
        Self::sized((mb_cols * 16, mb_rows * 16), (mb_cols * 8, mb_rows * 8))
    }
}

impl<S: Clone + Default> Planes<S> {
    /// With so many samples across and down in luma and in chroma.
    pub fn sized(luma: (usize, usize), chroma: (usize, usize)) -> Result<Self, Error> {
        Ok(Self {
            y: zeroed(luma.0 * luma.1)?,
            u: zeroed(chroma.0 * chroma.1)?,
            v: zeroed(chroma.0 * chroma.1)?,
            y_stride: luma.0,
            uv_stride: chroma.0,
            deep: size_of::<S>() > 1,
        })
    }

    /// The same samples in memory of their own.
    pub fn copied(&self) -> Result<Self, Error> {
        let of = |samples: &Vec<S>| {
            let mut out = Vec::new();
            out.try_reserve_exact(samples.len())
                .map_err(|_| Error::TooLarge)?;
            out.extend_from_slice(samples);
            Ok(out)
        };
        Ok(Self {
            y: of(&self.y)?,
            u: of(&self.u)?,
            v: of(&self.v)?,
            ..*self
        })
    }

    /// The samples of a plane, and how many are from one row to the next.
    pub fn plane(&self, plane: usize) -> (&[S], usize) {
        match plane {
            0 => (&self.y, self.y_stride),
            1 => (&self.u, self.uv_stride),
            _ => (&self.v, self.uv_stride),
        }
    }

    /// The samples of all planes, and how many are from one row to the next in each.
    pub fn all_mut(&mut self) -> [(&mut [S], usize); 3] {
        [
            (&mut self.y, self.y_stride),
            (&mut self.u, self.uv_stride),
            (&mut self.v, self.uv_stride),
        ]
    }
}

/// One plane of a [`Frame`]: rows of samples, `stride` bytes apart, top row first.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Plane<'a> {
    /// The samples, with whatever lies between the rows. One has a byte, or two in a
    /// [deep](Frame::is_deep) picture.
    pub data: &'a [u8],
    /// Bytes from one row to the next, at least those of the plane's width.
    pub stride: usize,
}

/// A decoded picture in YUV 4:2:0, of 8 bits a sample or more. Clones share the samples.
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
        size: (u32, u32),
        planes: [Vec<u8>; 3],
        strides: (usize, usize),
    ) -> Result<Self, Error> {
        Self::new(size, planes, strides, false)
    }

    /// As [`from_planes`](Self::from_planes), with samples of 10 bits as P010 has them: two bytes
    /// each, the low one first, and the bits are the highest of the 16. Deeper ones go in the same
    /// way.
    pub fn from_deep_planes(
        size: (u32, u32),
        planes: [Vec<u8>; 3],
        strides: (usize, usize),
    ) -> Result<Self, Error> {
        Self::new(size, planes, strides, true)
    }

    fn new(
        (width, height): (u32, u32),
        [y, u, v]: [Vec<u8>; 3],
        (y_stride, uv_stride): (usize, usize),
        deep: bool,
    ) -> Result<Self, Error> {
        let holds = |plane: &[u8], stride: usize, width: u32, height: u32| {
            let width = width as usize * if deep { 2 } else { 1 };
            let height = height as usize;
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
            deep,
        });
        Ok(Self {
            planes,
            width,
            height,
            colors: YuvColors::default(),
        })
    }

    /// The picture with its samples taken as `colors`.
    #[must_use]
    pub fn with_colors(self, colors: YuvColors) -> Self {
        Self { colors, ..self }
    }

    /// How its samples give colours.
    pub fn colors(&self) -> YuvColors {
        self.colors
    }

    /// Whether its samples have two bytes, as [`from_deep_planes`](Self::from_deep_planes) takes
    /// them.
    pub fn is_deep(&self) -> bool {
        self.planes.deep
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
        if self.is_deep() || self.colors.transfer != YuvTransfer::Sdr {
            return Still::from_frame(self)?.write_rgba(pixels);
        }
        let (width, height) = (self.width as usize, self.height as usize);
        rgba::convert(&self.planes, self.colors, (width, height), pixels);
        Ok(())
    }

    /// The bytes of the picture as RGBA8.
    pub fn rgba_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}
