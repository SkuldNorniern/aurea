//! Inter prediction: blocks copied from a reference picture at a motion vector, filtered when it
//! points between samples (RFC 6386 section 18). Outside the picture its edge samples repeat.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::modes::{MbInfo, Motion, Mv};
use super::tables::SIXTAP;
use crate::frame::Planes;

/// How samples between samples are made, from the frame tag's version.
#[derive(Clone, Copy, Debug)]
pub(super) struct Filters {
    bilinear: bool,
    /// Chroma vectors are cut to whole samples.
    whole_chroma: bool,
}

impl Filters {
    pub fn new(version: u8) -> Self {
        Self {
            bilinear: version != 0,
            whole_chroma: version == 3,
        }
    }
}

/// A plane of the reference picture.
#[derive(Clone, Copy)]
struct Source<'a> {
    data: &'a [u8],
    stride: usize,
    bilinear: bool,
}

/// A vector in eighths of a sample.
#[derive(Clone, Copy)]
struct Eighths {
    x: i32,
    y: i32,
}

/// Predicts macroblock `(col, row)` from `from`.
pub(super) fn macroblock(
    planes: &mut Planes,
    from: &Planes,
    (col, row): (usize, usize),
    info: &MbInfo,
    filters: Filters,
) {
    let source = |data, stride| Source {
        data,
        stride,
        bilinear: filters.bilinear,
    };
    let y_source = source(&from.y, from.y_stride);
    let (x, y) = (col * 16, row * 16);
    let luma = |mv: Mv| Eighths {
        x: i32::from(mv.x) * 2,
        y: i32::from(mv.y) * 2,
    };
    let split = info.motion == Motion::Split;
    if split {
        for (block, mv) in info.mvs.into_iter().enumerate() {
            let at = (x + block % 4 * 4, y + block / 4 * 4);
            y_source.block::<4>(&mut planes.y, at, luma(mv));
        }
    } else {
        y_source.block::<16>(&mut planes.y, (x, y), luma(info.mvs[0]));
    }
    let (x, y) = (col * 8, row * 8);
    let pairs = [(&from.u, &mut planes.u), (&from.v, &mut planes.v)];
    for (data, out) in pairs {
        let source = source(data, from.uv_stride);
        if split {
            for quarter in 0..4 {
                let (right, down) = (quarter % 2, quarter / 2);
                let mv = chroma(&info.mvs, right, down, filters);
                source.block::<4>(out, (x + right * 4, y + down * 4), mv);
            }
        } else {
            // a quarter of a luma sample is an eighth of a chroma one
            let mv = Eighths {
                x: i32::from(info.mvs[0].x),
                y: i32::from(info.mvs[0].y),
            };
            source.block::<8>(out, (x, y), filters.chroma(mv));
        }
    }
}

impl Filters {
    fn chroma(self, mv: Eighths) -> Eighths {
        if self.whole_chroma {
            Eighths {
                x: mv.x & !7,
                y: mv.y & !7,
            }
        } else {
            mv
        }
    }
}

/// The chroma vector of a quarter of a split macroblock: the average of its four luma ones.
fn chroma(mvs: &[Mv; 16], right: usize, down: usize, filters: Filters) -> Eighths {
    let first = down * 8 + right * 2;
    let four = [0, 1, 4, 5].map(|i| mvs[first + i]);
    let average = |sum: i32| (sum + if sum < 0 { -2 } else { 2 }) / 4;
    filters.chroma(Eighths {
        x: average(four.iter().map(|mv| i32::from(mv.x)).sum()),
        y: average(four.iter().map(|mv| i32::from(mv.y)).sum()),
    })
}

/// The most rows and columns a block of 16 reads: two before it and three after.
const REACH: usize = 21;

impl Source<'_> {
    /// Predicts the `N` by `N` block at `(x, y)` of `out`, a plane of the same size.
    fn block<const N: usize>(self, out: &mut [u8], (x, y): (usize, usize), mv: Eighths) {
        let out = &mut out[y * self.stride + x..];
        let left = x.cast_signed() + (mv.x >> 3) as isize - 2;
        let top = y.cast_signed() + (mv.y >> 3) as isize - 2;
        let across = (mv.x & 7) as usize;
        let down = (mv.y & 7) as usize;
        let rows = self.data.len() / self.stride;
        let inside = |start: isize, len: usize| {
            usize::try_from(start)
                .ok()
                .filter(|start| start + N + 5 <= len)
        };
        if let (Some(left), Some(top)) = (inside(left, self.stride), inside(top, rows)) {
            let from = &self.data[top * self.stride + left..];
            self.filter::<N>(out, from, self.stride, (across, down));
            return;
        }
        let mut near = [[0; REACH]; REACH];
        for (r, line) in near.iter_mut().take(N + 5).enumerate() {
            let row = (top + r.cast_signed()).clamp(0, rows.cast_signed() - 1);
            let row = &self.data[row.unsigned_abs() * self.stride..][..self.stride];
            for (c, sample) in line[..N + 5].iter_mut().enumerate() {
                let column = (left + c.cast_signed()).clamp(0, self.stride.cast_signed() - 1);
                *sample = row[column.unsigned_abs()];
            }
        }
        self.filter::<N>(out, near.as_flattened(), REACH, (across, down));
    }

    /// Filters the block two rows down and two columns right in `from` into `out`.
    fn filter<const N: usize>(
        self,
        out: &mut [u8],
        from: &[u8],
        stride: usize,
        (across, down): (usize, usize),
    ) {
        let lines = out.chunks_mut(self.stride).take(N);
        if across == 0 && down == 0 {
            for (line, from) in lines.zip(from[2 * stride..].chunks(stride)) {
                line[..N].copy_from_slice(&from[2..2 + N]);
            }
            return;
        }
        let taps = |eighths: usize| {
            if self.bilinear {
                let far = eighths as i16 * 16;
                [0, 0, 128 - far, far, 0, 0]
            } else {
                SIXTAP[eighths]
            }
        };
        // across first, over the rows the filter down needs too
        let mut middle = [[0; N]; REACH];
        let rows = &mut middle[..N + 5];
        for (line, from) in rows.iter_mut().zip(from.chunks(stride)) {
            if across == 0 {
                line.copy_from_slice(&from[2..2 + N]);
            } else {
                filter_across(line, &from[..N + 5], taps(across));
            }
        }
        for (line, rows) in lines.zip(middle.windows(6)) {
            if down == 0 {
                line[..N].copy_from_slice(&rows[2]);
            } else {
                filter_down(&mut line[..N], rows, taps(down));
            }
        }
    }
}

#[inline]
fn filter_across<const N: usize>(out: &mut [u8; N], from: &[u8], taps: [i16; 6]) {
    let taps = taps.map(i32::from);
    for (sample, near) in out.iter_mut().zip(from.windows(6)) {
        let sum: i32 = near.iter().zip(taps).map(|(s, t)| i32::from(*s) * t).sum();
        *sample = ((sum + 64) >> 7).clamp(0, 255) as u8;
    }
}

#[inline]
fn filter_down<const N: usize>(out: &mut [u8], rows: &[[u8; N]], taps: [i16; 6]) {
    let mut sums = [64; N];
    for (row, tap) in rows.iter().zip(taps) {
        for (sum, sample) in sums.iter_mut().zip(row) {
            *sum += i32::from(*sample) * i32::from(tap);
        }
    }
    for (sample, sum) in out.iter_mut().zip(sums) {
        *sample = (sum >> 7).clamp(0, 255) as u8;
    }
}
