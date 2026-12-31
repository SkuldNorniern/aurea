//! Pictures as YUV 4:2:0, as players and GPUs take them.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::planes::{Planes, Stored, with_planes};
use super::{Color, Layout, Still};
use crate::common::pack::{Packer, halved};
use crate::common::picture::Plane;
use crate::{Error, Frame, Plane as FramePlane, YuvColors, YuvMatrix, YuvTransfer};

/// Bits of the samples in a deep [`Frame`], wherever it is from.
const DEEP: u8 = 10;

impl Still {
    /// The picture in 4:2:0, with chroma of more samples averaged. One of more than 8 bits is
    /// [deep](Frame::is_deep). [`Error::Unsupported`] when [`Color::matrix`] is not one a [`Frame`]
    /// has.
    pub fn to_frame(&self) -> Result<Frame, Error> {
        let colors = self.frame_colors()?;
        let planes = with_planes!(&*self.planes, planes => self.pack(planes)?);
        let (width, _) = self.plane_size(0);
        let packer = Packer::new(self.depth, 0, self.depth > 8);
        let strides = (width * packer.bytes(), width.div_ceil(2) * packer.bytes());
        let frame = if packer.is_deep() {
            Frame::from_deep_planes(self.size(), planes, strides)
        } else {
            Frame::from_planes(self.size(), planes, strides)
        };
        Ok(frame?.with_colors(colors))
    }

    fn pack<S: Stored>(&self, planes: &[Plane<S>]) -> Result<[Vec<u8>; 3], Error> {
        let packer = Packer::new(self.depth, 0, self.depth > 8);
        let luma = packer.plane(self.rows::<S>(0), self.plane_size(0))?;
        Ok([
            luma,
            self.chroma(planes.get(1))?,
            self.chroma(planes.get(2))?,
        ])
    }

    /// A plane of chroma with a sample for each 2 by 2 pixels.
    fn chroma<S: Stored>(&self, plane: Option<&Plane<S>>) -> Result<Vec<u8>, Error> {
        let (width, height) = self.plane_size(0);
        let (width, height) = (width.div_ceil(2), height.div_ceil(2));
        // how many samples are averaged, as powers of two
        let (across, down) = match self.layout {
            Layout::Mono | Layout::Yuv420 => (0, 0),
            Layout::Yuv422 => (0, 1),
            Layout::Yuv444 => (1, 1),
        };
        let Some(plane) = plane else {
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
        let sizes = (0..3).map(|at| Layout::Yuv420.plane_size(at, size));
        let mut planes = Planes::new(if frame.is_deep() { DEEP } else { 8 }, sizes)?;
        let from = [frame.y(), frame.u(), frame.v()];
        match &mut planes {
            Planes::Bytes(planes) => take(planes, from, |[sample]| sample),
            Planes::Deep(planes) => take(planes, from, |sample| {
                u16::from_le_bytes(sample) >> (16 - DEEP)
            }),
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

/// Fills `planes` with the samples of a frame, each of `N` bytes.
fn take<S: Copy, const N: usize>(
    planes: &mut [Plane<S>],
    from: [FramePlane<'_>; 3],
    sample: impl Fn([u8; N]) -> S,
) {
    for (plane, from) in planes.iter_mut().zip(from) {
        let rows = plane.samples.chunks_mut(plane.stride.max(1));
        for (out, row) in rows.zip(from.data.chunks(from.stride)) {
            for (out, bytes) in out.iter_mut().zip(row.as_chunks().0) {
                *out = sample(*bytes);
            }
        }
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
            planes: Arc::new(Planes::Deep(vec![
                plane(501, 4),
                plane(400, 2),
                plane(600, 2),
            ])),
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
