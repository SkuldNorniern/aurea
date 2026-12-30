//! Pictures as YUV 4:2:0, as players and GPUs take them.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{Color, Layout, Still};
use crate::common::picture::{Plane, filled};
use crate::{Error, Frame, YuvColors, YuvMatrix, YuvTransfer};

/// Bits of the samples in a deep [`Frame`], wherever it is from.
const DEEP: u8 = 10;

/// Writes samples of `depth` bits, `sums` of so many as a power of two, in one byte or two.
struct Packer {
    deep: bool,
    /// To the left in two bytes, or to the right in one.
    shift: u32,
}

impl Packer {
    fn new(depth: u8, sums: u8) -> Self {
        let bits = u32::from(depth + sums);
        let deep = depth > 8;
        Self {
            deep,
            shift: if deep { 16 - bits } else { bits - 8 },
        }
    }

    const fn bytes(&self) -> usize {
        if self.deep { 2 } else { 1 }
    }

    #[inline(always)]
    fn put(&self, out: &mut [u8], sum: u32) {
        if self.deep {
            out.copy_from_slice(&((sum << self.shift) as u16).to_le_bytes());
        } else {
            out[0] = ((sum + ((1 << self.shift) >> 1)) >> self.shift).min(255) as u8;
        }
    }
}

impl Still {
    /// The picture in 4:2:0, with chroma of more samples averaged. One of more than 8 bits is
    /// [deep](Frame::is_deep). [`Error::Unsupported`] when [`Color::matrix`] is not one a [`Frame`]
    /// has.
    pub fn to_frame(&self) -> Result<Frame, Error> {
        let colors = self.frame_colors()?;
        let (width, height) = self.plane_size(0);
        let packer = Packer::new(self.depth, 0);
        let stride = width * packer.bytes();
        let mut luma = filled(stride * height, 0)?;
        for (out, row) in luma.chunks_exact_mut(stride).zip(self.rows(0)) {
            for (out, &sample) in out.chunks_exact_mut(packer.bytes()).zip(row) {
                packer.put(out, sample.into());
            }
        }
        let planes = [luma, self.chroma(1)?, self.chroma(2)?];
        let strides = (stride, width.div_ceil(2) * packer.bytes());
        let frame = if packer.deep {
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
        let packer = Packer::new(self.depth, across + down);
        let stride = width * packer.bytes();
        let mut out = filled(stride * height, 0)?;
        let Some(plane) = self.planes.get(plane) else {
            let grey = 1 << (self.depth - 1);
            for out in out.chunks_exact_mut(packer.bytes()) {
                packer.put(out, grey);
            }
            return Ok(out);
        };
        let (whole_width, whole_height) = self.plane_size(1);
        for (y, out) in out.chunks_exact_mut(stride).enumerate() {
            let first = y << down;
            let second = (first + (1 << down) - 1).min(whole_height - 1);
            let rows = [first, second].map(|y| plane.row(0, y, whole_width));
            let rows = &rows[..1 << down];
            for (x, out) in out.chunks_exact_mut(packer.bytes()).enumerate() {
                let first = x << across;
                let second = (first + (1 << across) - 1).min(whole_width - 1);
                let mut sum = 0;
                for row in rows {
                    sum += u32::from(row[first]);
                    if across > 0 {
                        sum += u32::from(row[second]);
                    }
                }
                packer.put(out, sum);
            }
        }
        Ok(out)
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
        /// Most rows of video that is not HD.
        const SD_ROWS: u32 = 576;
        let matrix = match self.color.matrix {
            1 => YuvMatrix::Bt709,
            4..=6 => YuvMatrix::Bt601,
            9 | 10 => YuvMatrix::Bt2020,
            2 if self.height <= SD_ROWS => YuvMatrix::Bt601,
            2 => YuvMatrix::Bt709,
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
