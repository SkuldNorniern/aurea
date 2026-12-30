//! Decoded pictures.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::header::{Format, RGB};
use super::sample::Sample;
use crate::common::pack::{self, Packer};
use crate::frame::Planes;
use crate::{Error, Frame, YuvColors, YuvMatrix};

/// The samples of a picture, of one byte or two.
#[derive(Clone, Debug)]
pub(super) enum Picture {
    Bytes(Arc<Planes>),
    Deep(Arc<Planes<u16>>),
}

/// A picture in one of the slots.
#[derive(Clone, Debug)]
pub(super) struct Kept {
    pub(super) picture: Picture,
    pub(super) size: (u32, u32),
    pub(super) format: Format,
}

impl Kept {
    /// The picture as players take it, chroma of more samples averaged.
    pub(super) fn show(&self) -> Result<Frame, Error> {
        let frame = match &self.picture {
            Picture::Bytes(planes) if self.format.shifts == (1, 1) => Frame {
                planes: Arc::clone(planes),
                width: self.size.0,
                height: self.size.1,
                colors: YuvColors::default(),
            },
            Picture::Bytes(planes) => self.packed(planes)?,
            Picture::Deep(planes) => self.packed(planes)?,
        };
        Ok(frame.with_colors(self.colors()?))
    }

    fn packed<S: Sample>(&self, planes: &Planes<S>) -> Result<Frame, Error> {
        let depth = self.format.depth;
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let packer = Packer::new(depth, 0);
        let (samples, stride) = planes.plane(0);
        let luma = packer.plane(samples.chunks(stride), (width, height))?;
        let (across, down) = self.format.shifts;
        let chroma = |plane: usize| {
            let (samples, stride) = planes.plane(plane);
            let size = (width.div_ceil(1 << across), height.div_ceil(1 << down));
            let row = |y: usize| &samples[y * stride..][..size.0];
            let sums = (1 - across, 1 - down);
            pack::halved(
                row,
                size,
                (width.div_ceil(2), height.div_ceil(2)),
                sums,
                depth,
            )
        };
        let planes: [Vec<u8>; 3] = [luma, chroma(1)?, chroma(2)?];
        let strides = (width * packer.bytes(), width.div_ceil(2) * packer.bytes());
        if packer.is_deep() {
            Frame::from_deep_planes(self.size, planes, strides)
        } else {
            Frame::from_planes(self.size, planes, strides)
        }
    }

    fn colors(&self) -> Result<YuvColors, Error> {
        let matrix = match self.format.space {
            RGB => return Err(Error::Unsupported),
            1 | 3 => YuvMatrix::Bt601,
            2 | 4 => YuvMatrix::Bt709,
            5 => YuvMatrix::Bt2020,
            _ => YuvMatrix::of_height(self.size.1),
        };
        Ok(YuvColors::new(matrix, self.format.full_range))
    }
}
