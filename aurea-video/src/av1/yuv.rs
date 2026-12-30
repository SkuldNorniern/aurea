//! Pictures as YUV 4:2:0, as players and GPUs take them.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{Color, Layout, Still};
use crate::common::pack::{Packer, halved};
use crate::common::picture::Plane;
use crate::{Error, Frame, YuvColors, YuvMatrix, YuvTransfer};

/// Bits of the samples in a deep [`Frame`], wherever it is from.
const DEEP: u8 = 10;

impl Still {
    /// The picture in 4:2:0, with chroma of more samples averaged. One of more than 8 bits is
    /// [deep](Frame::is_deep). [`Error::Unsupported`] when [`Color::matrix`] is not one a [`Frame`]
    /// has.
    pub fn to_frame(&self) -> Result<Frame, Error> {
        let colors = self.frame_colors()?;
        let (width, height) = self.plane_size(0);
        let packer = Packer::new(self.depth, 0, self.depth > 8);
        let luma = packer.plane(self.rows(0), (width, height))?;
        let planes = [luma, self.chroma(1)?, self.chroma(2)?];
        let strides = (width * packer.bytes(), width.div_ceil(2) * packer.bytes());
        let frame = if packer.is_deep() {
            Frame::from_deep_planes(self.size(), planes, strides)
        } else {
            Frame::from_planes(self.size(), planes, strides)
        };
        Ok(frame?.with_colors(colors))
    }

    /// A plane of chroma with a sample for each 2 by 2 pixels.
    fn chroma(&self, plane: usize) -> Result<Vec<u8>, Error> {
        let (width, height) = self.plane_size(0);
        let (width, height) = (width.div_ceil(2), height.div_ceil(2));
        // how many samples are averaged, as powers of two
        let (across, down) = match self.layout {
            Layout::Mono | Layout::Yuv420 => (0, 0),
            Layout::Yuv422 => (0, 1),
            Layout::Yuv444 => (1, 1),
        };
        let Some(plane) = self.planes.get(plane) else {
            return Packer::new(self.depth, 0, self.depth > 8).grey((width, height));
        };
        let whole = self.plane_size(1);
        let row = |y: usize| plane.row(0, y, whole.0);
        let packer = Packer::new(self.depth, across + down, self.depth > 8);
        halved(row, whole, (width, height), (across, down), &packer)
    }

    /// The picture of a player's `frame`, for its colours.
    pub(crate) fn from_frame(frame: &Frame) -> Result<Self, Error> {
        let colors = frame.colors();
        let size = (frame.width(), frame.height());
        let mut planes = Vec::new();
        for (at, from) in [frame.y(), frame.u(), frame.v()].into_iter().enumerate() {
            let (width, height) = Layout::Yuv420.plane_size(at, size);
            let mut plane = Plane::new(width, height)?;
            for (y, row) in from.data.chunks(from.stride).take(height).enumerate() {
                let out = plane.row_mut(0, y, width);
                if frame.is_deep() {
                    for (out, sample) in out.iter_mut().zip(row.as_chunks().0) {
                        *out = u16::from_le_bytes(*sample) >> (16 - DEEP);
                    }
                } else {
                    for (out, &sample) in out.iter_mut().zip(row) {
                        *out = sample.into();
                    }
                }
            }
            planes.push(plane);
        }
        Ok(Self {
            width: size.0,
            height: size.1,
            depth: if frame.is_deep() { DEEP } else { 8 },
            layout: Layout::Yuv420,
            color: Color {
                matrix: match colors.matrix {
                    YuvMatrix::Bt601 => 6,
                    YuvMatrix::Bt709 => 1,
                    YuvMatrix::Bt2020 => 9,
                },
                transfer: match colors.transfer {
                    YuvTransfer::Sdr => 1,
                    YuvTransfer::Pq => 16,
                    YuvTransfer::Hlg => 18,
                },
                full_range: colors.full_range,
                ..Color::default()
            },
            planes: Arc::new(planes),
        })
    }

    fn frame_colors(&self) -> Result<YuvColors, Error> {
        let matrix = match self.color.matrix {
            1 => YuvMatrix::Bt709,
            4..=6 => YuvMatrix::Bt601,
            9 | 10 => YuvMatrix::Bt2020,
            2 => YuvMatrix::of_height(self.height),
            _ => return Err(Error::Unsupported),
        };
        let colors = YuvColors::new(matrix, self.color.full_range);
        Ok(colors.transfer(YuvTransfer::from_code(self.color.transfer)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn ten_bits_stay_in_a_frame_and_give_its_colours() {
        let plane = |sample, side| Plane {
            samples: vec![sample; side * side],
            stride: side,
        };
        let still = Still {
            width: 4,
            height: 4,
            depth: 10,
            layout: Layout::Yuv420,
            color: Color {
                matrix: 9,
                ..Color::default()
            },
            planes: Arc::new(vec![plane(501, 4), plane(400, 2), plane(600, 2)]),
        };
        let frame = still.to_frame().unwrap();
        assert!(frame.is_deep());
        assert_eq!(frame.y().data[..2], (501_u16 << 6).to_le_bytes());
        let (mut own, mut there) = (Vec::new(), Vec::new());
        still.to_rgba(&mut own).unwrap();
        frame.to_rgba(&mut there).unwrap();
        assert_eq!(own, there);
    }
}
