//! What samples a picture has, and how players take it.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::pack::{self, Packer};
use super::sample::{Picture, Sample};
use crate::frame::Planes;
use crate::{Error, Frame, YuvColors};

/// How chroma is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Chroma {
    None,
    #[default]
    Quarter,
    Half,
    Whole,
}

impl Chroma {
    /// By the code of `chroma_format_idc`.
    pub(crate) const fn of(code: u32) -> Self {
        match code {
            0 => Self::None,
            1 => Self::Quarter,
            2 => Self::Half,
            _ => Self::Whole,
        }
    }

    /// How many times fewer samples it has across and down, as powers of two.
    pub(crate) const fn shifts(self) -> (u8, u8) {
        match self {
            Self::None | Self::Quarter => (1, 1),
            Self::Half => (1, 0),
            Self::Whole => (0, 0),
        }
    }

    /// Whether it has blocks of its own, and is not like luma.
    pub(crate) const fn is_apart(self) -> bool {
        matches!(self, Self::Quarter | Self::Half)
    }
}

/// The part of a decoded picture that is shown.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub(crate) chroma: Chroma,
    pub(crate) depth: u8,
    pub(crate) chroma_depth: u8,
    /// The samples that are shown, across and down.
    pub(crate) size: (u32, u32),
    /// The first of them.
    pub(crate) corner: (usize, usize),
    pub(crate) colors: YuvColors,
}

impl Layout {
    /// Samples for a picture of so many in luma, of which those of chroma are grey if there are none.
    pub(crate) fn planes<S: Sample>(
        chroma: Chroma,
        depth: u8,
        (width, height): (usize, usize),
    ) -> Result<Planes<S>, Error> {
        let (across, down) = chroma.shifts();
        let mut planes = Planes::sized((width, height), (width >> across, height >> down))?;
        if chroma == Chroma::None {
            let grey = S::of(1 << (depth - 1));
            planes.u.fill(grey);
            planes.v.fill(grey);
        }
        Ok(planes)
    }

    /// The picture as players take it.
    pub(crate) fn show(&self, picture: &Picture) -> Result<Frame, Error> {
        let frame = match picture {
            Picture::Bytes(planes) => {
                let is_same = self.chroma.shifts() == (1, 1) && self.depth == 8;
                if is_same && self.corner == (0, 0) {
                    let (width, height) = self.size;
                    Frame {
                        planes: Arc::clone(planes),
                        width,
                        height,
                        colors: Default::default(),
                    }
                } else {
                    self.packed(planes)?
                }
            }
            Picture::Deep(planes) => self.packed(planes)?,
        };
        Ok(frame.with_colors(self.colors))
    }

    fn packed<S: Sample>(&self, planes: &Planes<S>) -> Result<Frame, Error> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let (left, top) = self.corner;
        let is_deep = self.depth.max(self.chroma_depth) > 8;
        let packer = Packer::new(self.depth, 0, is_deep);
        let (samples, stride) = planes.plane(0);
        let rows = samples.chunks(stride).skip(top).map(|row| &row[left..]);
        let luma = packer.plane(rows, (width, height))?;
        let (across, down) = self.chroma.shifts();
        let chroma = |plane: usize| {
            let (samples, stride) = planes.plane(plane);
            let from = (width.div_ceil(1 << across), height.div_ceil(1 << down));
            let row =
                |y: usize| &samples[(y + (top >> down)) * stride + (left >> across)..][..from.0];
            let to = (width.div_ceil(2), height.div_ceil(2));
            let sums = (1 - across, 1 - down);
            let packer = Packer::new(self.chroma_depth, sums.0 + sums.1, is_deep);
            pack::halved(row, from, to, sums, &packer)
        };
        let planes: [Vec<u8>; 3] = [luma, chroma(1)?, chroma(2)?];
        let strides = (width * packer.bytes(), width.div_ceil(2) * packer.bytes());
        if is_deep {
            Frame::from_deep_planes(self.size, planes, strides)
        } else {
            Frame::from_planes(self.size, planes, strides)
        }
    }
}
