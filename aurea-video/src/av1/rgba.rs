//! Samples of any depth and layout to RGBA8.

use alloc::vec::Vec;

use super::planes::{Planes, with_planes};
use super::tone::Tone;
use super::{Color, Layout, Still};
use crate::common::crew::{each, threads};
use crate::common::lane::{Lane, Samples, Short};
use crate::common::picture::{Plane, filled, zeroed};
use crate::common::sample::Sample;
use crate::{Error, YuvMatrix, YuvTransfer};

/// Bits of the samples when they are turned to colours, whatever the picture has.
const DEPTH: u8 = 12;
/// What the factors of [`Factors::add`] are for.
const ADDED: i16 = 1024;

/// Factors of luma, Cb, Cr and 1 to red, green and blue from 0 to 255.
struct Factors {
    exact: [[f32; 4]; 3],
    /// In 65536ths, the last one of [`ADDED`].
    fixed: [[i16; 4]; 3],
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
        let fixed = |value: f32| (value * 65536.0 + if value < 0.0 { -0.5 } else { 0.5 }) as i16;
        let scale = f32::from(1_u16 << (DEPTH - still.depth));
        let exact = [0, 1, 2].map(|at| {
            let add = -luma[at] * black - (cb[at] + cr[at]) * grey;
            [luma[at] / scale, cb[at] / scale, cr[at] / scale, add]
        });
        Ok(Self {
            exact,
            fixed: exact
                .map(|[luma, cb, cr, add]| [luma, cb, cr, add / f32::from(ADDED)].map(fixed)),
        })
    }

    #[inline(always)]
    fn rgba(&self, [luma, cb, cr]: [Short; 3], pixels: &mut [[u8; 4]; 8]) {
        let samples = [luma, cb, cr, Short::all(ADDED)];
        let color = |by: [i16; 4]| Short::weigh(samples, by).within(Short::zero(), Short::all(255));
        Short::rgba(self.fixed.map(color), pixels);
    }

    /// Red, green and blue from 0 to 1.
    #[inline]
    fn exact(&self, samples: [u16; 3]) -> [f32; 3] {
        let [luma, cb, cr] = samples.map(f32::from);
        self.exact
            .map(|by| (by[0] * luma + by[1] * cb + by[2] * cr + by[3]) / 255.0)
    }
}

pub(super) fn convert(still: &Still, pixels: &mut Vec<u8>) -> Result<(), Error> {
    let (width, height) = still.plane_size(0);
    let len = width * height * 4;
    if pixels.capacity() < len {
        *pixels = zeroed(len)?;
    }
    // all of it is written over
    pixels.resize(len, 0);
    convert_into(still, pixels)
}

/// Converts into pixels of the picture's size.
pub(super) fn convert_into(still: &Still, pixels: &mut [u8]) -> Result<(), Error> {
    let factors = Factors::new(still)?;
    let color = still.color;
    let tone = Tone::new(YuvTransfer::from_code(color.transfer), color.primaries)?;
    let (width, height) = still.plane_size(0);
    let threads = threads(width as u64 * height as u64);
    let rows = height.div_ceil(threads).max(1);
    let jobs = pixels.chunks_mut(rows * width * 4).enumerate().collect();
    each(jobs, threads, |(at, pixels)| {
        let how = (&factors, tone.as_ref());
        with_planes!(&*still.planes, planes => convert_rows(still, planes, how, at * rows, pixels))
    })?;
    Ok(())
}

/// Converts the rows from `first` on, as many as `pixels` has.
fn convert_rows<S: Sample>(
    still: &Still,
    planes: &[Plane<S>],
    (factors, tone): (&Factors, Option<&Tone>),
    first: usize,
    pixels: &mut [u8],
) -> Result<(), Error> {
    let (width, _) = still.plane_size(0);
    // eight at once, and what is over is cut off
    let whole = width.next_multiple_of(8);
    let mut line = filled(whole, [0; 4])?;
    let mut luma = filled(whole, 0)?;
    let more = DEPTH - still.depth;
    let mut chroma = [Upsampled::new(still)?, Upsampled::new(still)?];
    for (at, out) in pixels.chunks_mut(4 * width).enumerate() {
        let y = first + at;
        for (at, chroma) in chroma.iter_mut().enumerate() {
            if let Some(plane) = planes.get(at + 1) {
                chroma.fill(still, plane, y);
            }
        }
        for (out, sample) in luma.iter_mut().zip(planes[0].row(0, y, width)) {
            *out = (sample.value() as u16) << more;
        }
        let [cb, cr] = [&chroma[0].row, &chroma[1].row].map(|row| row.as_chunks().0);
        let samples = luma.as_chunks().0.iter().zip(cb.iter().zip(cr));
        for (pixels, (luma, (cb, cr))) in line.as_chunks_mut().0.iter_mut().zip(samples) {
            let Some(tone) = tone else {
                factors.rgba([luma, cb, cr].map(Short::load), pixels);
                continue;
            };
            let samples = luma.iter().zip(cb.iter().zip(cr));
            for (pixel, (&luma, (&cb, &cr))) in pixels.iter_mut().zip(samples) {
                *pixel = tone.pixel(factors.exact([luma, cb, cr]));
            }
        }
        out.copy_from_slice(line[..width].as_flattened());
    }
    Ok(())
}

/// A row of chroma with a value for each pixel, of [`DEPTH`] bits.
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
            row: filled((width << across).next_multiple_of(8), 0)?,
            narrow: filled(width, 0)?,
        })
    }

    /// Reads what a row of pixels has, samples by how near they are: 3 to 1 in each direction.
    fn fill<S: Sample>(&mut self, still: &Still, from: &Plane<S>, y: usize) {
        let (width, height) = still.plane_size(1);
        let (across, down) = still.layout.shifts();
        let near = y >> down;
        let far = match (down, y & 1) {
            (0, _) => near,
            (_, 0) => near.saturating_sub(1),
            _ => (near + 1).min(height - 1),
        };
        let rows = from.row(0, near, width).iter().zip(from.row(0, far, width));
        let rows = rows.map(|(near, far)| (near.value() as u16, far.value() as u16));
        // sums of 16 samples to the bits wanted
        let less = still.depth + 4 - DEPTH;
        let half = (1 << less) >> 1;
        let cut = |sum: u16| (sum + half) >> less;
        if across == 0 {
            for (out, (near, far)) in self.row.iter_mut().zip(rows) {
                *out = cut((3 * near + far) << 2);
            }
            return;
        }
        for (out, (near, far)) in self.narrow.iter_mut().zip(rows) {
            *out = 3 * near + far;
        }
        let narrow = &self.narrow[..];
        self.row[0] = cut(narrow[0] << 2);
        self.row[2 * width - 1] = cut(narrow[width - 1] << 2);
        let inner = self.row[1..2 * width - 1].as_chunks_mut::<2>().0;
        for (out, near) in inner.iter_mut().zip(narrow.windows(2)) {
            *out = [3 * near[0] + near[1], near[0] + 3 * near[1]].map(cut);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;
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
            planes: Arc::new(Planes::Deep(planes.collect())),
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
        let rows: Vec<_> = joined.rows::<u16>(0).map(<[u16]>::to_vec).collect();
        assert_eq!(rows[..3], vec![vec![1, 1, 1, 2, 2]; 3]);
        assert_eq!(rows[3..], [[3, 3, 3, 4, 4]]);
        assert_eq!(Still::join(&parts, 2, (7, 4)).err(), Some(Error::Damaged));
        assert_eq!(
            Still::join(&parts[..3], 2, (5, 4)).err(),
            Some(Error::Damaged)
        );
    }
}
