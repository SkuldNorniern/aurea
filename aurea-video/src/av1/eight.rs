//! Pictures as YUV 4:2:0 in 8 bits, as players and GPUs take them.

use alloc::vec::Vec;

use super::picture::filled;
use super::{Layout, Still};
use crate::{Error, Frame, YuvColors, YuvMatrix};

impl Still {
    /// The picture in 8 bits and 4:2:0. Deeper samples are rounded, and chroma of more samples is
    /// averaged. [`Error::Unsupported`] when [`Color::matrix`](super::Color::matrix) is not one a
    /// [`Frame`] has.
    pub fn to_frame(&self) -> Result<Frame, Error> {
        let colors = self.frame_colors()?;
        let (width, height) = self.plane_size(0);
        let shift = self.depth - 8;
        let half = (1 << shift) >> 1;
        let mut luma = filled(width * height, 0)?;
        for (out, row) in luma.chunks_exact_mut(width).zip(self.rows(0)) {
            for (out, &sample) in out.iter_mut().zip(row) {
                *out = ((sample + half) >> shift).min(255) as u8;
            }
        }
        let planes = [luma, self.chroma(1)?, self.chroma(2)?];
        let frame = Frame::from_planes(self.size(), planes, (width, width.div_ceil(2)))?;
        Ok(frame.with_colors(colors))
    }

    /// A plane of chroma with a sample for each 2 by 2 pixels.
    fn chroma(&self, plane: usize) -> Result<Vec<u8>, Error> {
        /// No colour.
        const GRAY: u8 = 128;
        let (width, height) = self.plane_size(0);
        let (width, height) = (width.div_ceil(2), height.div_ceil(2));
        let mut out = filled(width * height, GRAY)?;
        let Some(plane) = self.planes.get(plane) else {
            return Ok(out);
        };
        let (whole_width, whole_height) = self.plane_size(1);
        // how many samples are averaged, as powers of two
        let (across, down) = match self.layout {
            Layout::Mono | Layout::Yuv420 => (0, 0),
            Layout::Yuv422 => (0, 1),
            Layout::Yuv444 => (1, 1),
        };
        let shift = u32::from(self.depth) - 8 + across + down;
        let half = (1 << shift) >> 1;
        for (y, out) in out.chunks_exact_mut(width).enumerate() {
            let first = y << down;
            let second = (first + (1 << down) - 1).min(whole_height - 1);
            let rows = [first, second].map(|y| plane.row(0, y, whole_width));
            let rows = &rows[..1 << down];
            for (x, out) in out.iter_mut().enumerate() {
                let first = x << across;
                let second = (first + (1 << across) - 1).min(whole_width - 1);
                let mut sum = half;
                for row in rows {
                    sum += u32::from(row[first]);
                    if across > 0 {
                        sum += u32::from(row[second]);
                    }
                }
                *out = (sum >> shift).min(255) as u8;
            }
        }
        Ok(out)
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
        Ok(YuvColors::new(matrix, self.color.full_range))
    }
}
