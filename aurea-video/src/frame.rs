//! A decoded picture: a luma plane and two chroma planes of half the size.

use crate::{Error, rgba};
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
}

impl Frame {
    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Luma, one sample a pixel, 16 (black) to 235 (white).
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

    /// Converts the picture to RGBA8 (BT.601), opaque, replacing what `pixels` holds and reusing
    /// its allocation when it is large enough.
    pub fn to_rgba(&self, pixels: &mut Vec<u8>) -> Result<(), Error> {
        let (width, height) = (self.width as usize, self.height as usize);
        rgba::convert(&self.planes, width, height, pixels)
    }
}
