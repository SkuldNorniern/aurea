//! Samples of any depth and layout to RGBA8.

use alloc::vec::Vec;

use super::{Color, Layout, Still};
use crate::{Error, YuvMatrix};

/// Bits the factors have after the point.
const POINT: u32 = 18;
/// Chroma is a sum of 16 samples.
const CHROMA_POINT: u32 = 4;

/// Red, green and blue from luma, Cb and Cr, and what is added to each.
struct Factors {
    luma: [i32; 3],
    cb: [i32; 3],
    cr: [i32; 3],
    add: [i32; 3],
}

/// The parts of red and blue in luma.
fn luma_parts(color: Color) -> Result<(f32, f32), Error> {
    Ok(match (color.matrix, color.primaries) {
        (1, _) | (12, 1) => YuvMatrix::Bt709.luma_parts(),
        // unspecified is taken as what most cameras and encoders write
        (2 | 5 | 6, _) | (12, 2 | 5) => YuvMatrix::Bt601.luma_parts(),
        (9 | 10, _) | (12, 9) => YuvMatrix::Bt2020.luma_parts(),
        (4, _) => (0.3, 0.11),
        (7, _) | (12, 6 | 7) => (0.212, 0.087),
        // Display P3
        (12, 12) => (0.229, 0.0793),
        _ => return Err(Error::Unsupported),
    })
}

impl Factors {
    fn new(still: &Still) -> Result<Self, Error> {
        const IDENTITY: u8 = 0;
        const YCGCO: u8 = 8;
        let color = still.color;
        // by luma, then by Cb and Cr
        let (mut luma, chroma) = match color.matrix {
            _ if still.layout == Layout::Mono => ([1.0; 3], [[0.0; 3]; 2]),
            IDENTITY if still.layout != Layout::Yuv444 => return Err(Error::Damaged),
            IDENTITY => ([0.0, 1.0, 0.0], [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]),
            YCGCO => ([1.0; 3], [[-1.0, 1.0, -1.0], [1.0, 0.0, -1.0]]),
            _ => {
                let (red, blue) = luma_parts(color)?;
                let green = 1.0 - red - blue;
                let (cb, cr) = (2.0 * (1.0 - blue), 2.0 * (1.0 - red));
                let cb = [0.0, -cb * blue / green, cb];
                ([1.0; 3], [cb, [cr, -cr * red / green, 0.0]])
            }
        };
        let [mut cb, mut cr] = chroma;
        let most = ((1u32 << still.depth) - 1) as f32;
        let unit = (1u32 << (still.depth - 8)) as f32;
        let (black, luma_range, chroma_range) = if color.full_range {
            (0.0, most, most)
        } else {
            (16.0 * unit, 219.0 * unit, 224.0 * unit)
        };
        // the planes of the identity are all like luma
        let (grey, chroma_range) = if color.matrix == IDENTITY {
            (black, luma_range)
        } else {
            (128.0 * unit, chroma_range)
        };
        luma = luma.map(|factor: f32| factor * 255.0 / luma_range);
        cb = cb.map(|factor: f32| factor * 255.0 / chroma_range);
        cr = cr.map(|factor: f32| factor * 255.0 / chroma_range);
        let fixed = |value: f32, bits: u32| {
            let value = value * (1u32 << bits) as f32;
            (value + if value < 0.0 { -0.5 } else { 0.5 }) as i32
        };
        Ok(Self {
            add: [0, 1, 2]
                .map(|at| fixed(0.5 - luma[at] * black - (cb[at] + cr[at]) * grey, POINT)),
            luma: luma.map(|factor| fixed(factor, POINT)),
            cb: cb.map(|factor| fixed(factor, POINT - CHROMA_POINT)),
            cr: cr.map(|factor| fixed(factor, POINT - CHROMA_POINT)),
        })
    }

    #[inline(always)]
    fn rgba(&self, luma: u16, cb: u16, cr: u16) -> [u8; 4] {
        let [luma, cb, cr] = [luma, cb, cr].map(i32::from);
        let one = |at: usize| {
            let sum = luma * self.luma[at] + cb * self.cb[at] + cr * self.cr[at] + self.add[at];
            (sum >> POINT).clamp(0, 255) as u32
        };
        (one(0) | one(1) << 8 | one(2) << 16 | 0xFF << 24).to_le_bytes()
    }
}

pub(super) fn convert(still: &Still, pixels: &mut Vec<u8>) -> Result<(), Error> {
    let factors = Factors::new(still)?;
    let (width, height) = still.plane_size(0);
    let len = width * height * 4;
    pixels.truncate(len);
    pixels
        .try_reserve_exact(len - pixels.len())
        .map_err(|_| Error::TooLarge)?;
    pixels.resize(len, 0);
    let mut chroma = [Upsampled::new(still)?, Upsampled::new(still)?];
    for (y, line) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (at, chroma) in chroma.iter_mut().enumerate() {
            chroma.fill(still, at + 1, y);
        }
        let [cb, cr] = &chroma;
        let samples = still.planes[0].row(0, y, width).iter();
        let samples = samples.zip(cb.row.iter().zip(&cr.row));
        for (pixel, (&luma, (&cb, &cr))) in line.as_chunks_mut().0.iter_mut().zip(samples) {
            *pixel = factors.rgba(luma, cb, cr);
        }
    }
    Ok(())
}

/// A row of chroma with a value for each pixel, 16 times the samples.
struct Upsampled {
    row: Vec<u16>,
    /// The samples of a row before they are spread across.
    narrow: Vec<u16>,
}

impl Upsampled {
    fn new(still: &Still) -> Result<Self, Error> {
        let (width, _) = still.plane_size(1);
        let (across, _) = still.layout.shifts();
        Ok(Self {
            // two for each sample, one more than there are pixels when they are odd
            row: super::picture::filled(width << across, 0)?,
            narrow: super::picture::filled(width, 0)?,
        })
    }

    /// Reads what a row of pixels has, samples by how near they are: 3 to 1 in each direction.
    fn fill(&mut self, still: &Still, plane: usize, y: usize) {
        let Some(from) = still.planes.get(plane) else {
            return;
        };
        let (width, height) = still.plane_size(plane);
        let (across, down) = still.layout.shifts();
        let near = y >> down;
        let far = match (down, y & 1) {
            (0, _) => near,
            (_, 0) => near.saturating_sub(1),
            _ => (near + 1).min(height - 1),
        };
        let rows = from.row(0, near, width).iter().zip(from.row(0, far, width));
        if across == 0 {
            for (out, (near, far)) in self.row.iter_mut().zip(rows) {
                *out = (3 * near + far) << 2;
            }
            return;
        }
        for (out, (near, far)) in self.narrow.iter_mut().zip(rows) {
            *out = 3 * near + far;
        }
        let narrow = &self.narrow[..];
        self.row[0] = narrow[0] << 2;
        self.row[2 * width - 1] = narrow[width - 1] << 2;
        let inner = self.row[1..2 * width - 1].as_chunks_mut::<2>().0;
        for (out, near) in inner.iter_mut().zip(narrow.windows(2)) {
            *out = [3 * near[0] + near[1], near[0] + 3 * near[1]];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::picture::Plane;
    use super::*;
    use alloc::vec;

    /// A picture that has the same samples all over.
    fn flat(layout: Layout, depth: u8, color: Color, samples: [u16; 3]) -> Still {
        let planes = samples[..layout.planes()].iter().map(|&sample| Plane {
            samples: vec![sample; 9],
            stride: 3,
        });
        Still {
            width: 3,
            height: 3,
            depth,
            layout,
            color,
            planes: planes.collect(),
        }
    }

    #[test]
    fn white_and_black_are_exact_in_every_depth_layout_and_matrix() {
        let layouts = [Layout::Mono, Layout::Yuv420, Layout::Yuv422, Layout::Yuv444];
        for (layout, depth) in layouts.iter().flat_map(|&at| [8, 10, 12].map(|d| (at, d))) {
            for (matrix, full_range) in [1, 2, 4, 5, 6, 7, 8, 9]
                .iter()
                .flat_map(|&m| [(m, false), (m, true)])
            {
                let color = Color {
                    matrix,
                    full_range,
                    ..Color::default()
                };
                let unit = 1 << (depth - 8);
                let (black, white) = if full_range {
                    (0, 256 * unit - 1)
                } else {
                    (16 * unit, 235 * unit)
                };
                for (luma, want) in [(black, 0), (white, 255)] {
                    let still = flat(layout, depth, color, [luma, 128 * unit, 128 * unit]);
                    let mut pixels = Vec::new();
                    still.to_rgba(&mut pixels).unwrap();
                    let want = [want, want, want, 255];
                    assert!(pixels.chunks(4).all(|pixel| pixel == want), "{still:?}");
                }
            }
        }
    }

    #[test]
    fn joined_parts_lie_side_by_side_and_are_cut_to_the_size() {
        let part = |luma| flat(Layout::Yuv444, 8, Color::default(), [luma, 0, 0]);
        let parts = [part(1), part(2), part(3), part(4)];
        let joined = Still::join(&parts, 2, (5, 4)).unwrap();
        let rows: Vec<_> = joined.rows(0).map(<[u16]>::to_vec).collect();
        assert_eq!(rows[..3], vec![vec![1, 1, 1, 2, 2]; 3]);
        assert_eq!(rows[3..], [[3, 3, 3, 4, 4]]);
        assert_eq!(Still::join(&parts, 2, (7, 4)).err(), Some(Error::Damaged));
        assert_eq!(
            Still::join(&parts[..3], 2, (5, 4)).err(),
            Some(Error::Damaged)
        );
    }
}
