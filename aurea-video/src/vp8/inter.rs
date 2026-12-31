//! Inter prediction: blocks copied from a reference picture at a motion vector, filtered when it
//! points between samples (RFC 6386 section 18). Outside the picture its edge samples repeat.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::modes::{MbInfo, Motion, Mv};
use super::tables::SIXTAP;
use crate::common::block::{self, Look};
use crate::common::sample::{How, Sample};
use crate::common::weigh::Lines;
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
    let mut edge = [0; REACH * REACH];
    let split = info.motion == Motion::Split;
    if split {
        for first in [0, 2, 8, 10] {
            let four = [0, 1, 4, 5].map(|block| first + block);
            let place = |block: usize| (x + block % 4 * 4, y + block / 4 * 4);
            let mv = info.mvs[first];
            if four.iter().all(|&block| info.mvs[block] == mv) {
                y_source.block::<8>(&mut planes.y, place(first), luma(mv), &mut edge);
                continue;
            }
            for block in four {
                y_source.block::<4>(
                    &mut planes.y,
                    place(block),
                    luma(info.mvs[block]),
                    &mut edge,
                );
            }
        }
    } else {
        y_source.block::<16>(&mut planes.y, (x, y), luma(info.mvs[0]), &mut edge);
    }
    let (x, y) = (col * 8, row * 8);
    let pairs = [(&from.u, &mut planes.u), (&from.v, &mut planes.v)];
    for (data, out) in pairs {
        let source = source(data, from.uv_stride);
        if split {
            for quarter in 0..4 {
                let (right, down) = (quarter % 2, quarter / 2);
                let mv = chroma(&info.mvs, right, down, filters);
                source.block::<4>(out, (x + right * 4, y + down * 4), mv, &mut edge);
            }
        } else {
            // a quarter of a luma sample is an eighth of a chroma one
            let mv = Eighths {
                x: i32::from(info.mvs[0].x),
                y: i32::from(info.mvs[0].y),
            };
            source.block::<8>(out, (x, y), filters.chroma(mv), &mut edge);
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

/// The samples before and after one that its sum reads, and the rows and columns a block of 16 does.
const BEFORE: usize = 3;
const AFTER: usize = 4;
const REACH: usize = 16 + BEFORE + AFTER;

/// Room for the samples around a block when some are outside the picture.
type Edge = [u8; REACH * REACH];

impl Source<'_> {
    /// Predicts the `N` by `N` block at `(x, y)` of `out`, a plane of the same size.
    fn block<const N: usize>(
        self,
        out: &mut [u8],
        (x, y): (usize, usize),
        mv: Eighths,
        edge: &mut Edge,
    ) {
        let look = Look {
            x: x as i32 + (mv.x >> 3),
            y: y as i32 + (mv.y >> 3),
            across: (mv.x & 7) as usize,
            down: (mv.y & 7) as usize,
            width: N,
            height: N,
        };
        let from = block::Source {
            samples: self.data,
            stride: self.stride,
            size: (self.stride, self.data.len() / self.stride),
            depth: 8,
        };
        let (from, stride) = from.around(look, (BEFORE, AFTER), (edge, REACH));
        let rows = out[y * self.stride + x..]
            .chunks_mut(self.stride)
            .take(N)
            .map(|row| &mut row[..N]);
        self.filter::<N>(rows, (from, stride), (look.across, look.down));
    }

    /// Filters the block whose first sample is `BEFORE` rows down and columns right in `from` into
    /// the rows of `out`.
    fn filter<'a, const N: usize>(
        self,
        out: impl Iterator<Item = &'a mut [u8]>,
        (from, stride): (&[u8], usize),
        (across, down): (usize, usize),
    ) {
        let first = BEFORE * stride;
        let lines = |samples, stride, step| Lines {
            samples,
            stride,
            step,
        };
        match (across, down) {
            (0, 0) => {
                for (out, from) in out.zip(from[first + BEFORE..].chunks(stride)) {
                    if let (Some(out), Some(from)) =
                        (out.first_chunk_mut::<N>(), from.first_chunk())
                    {
                        *out = *from;
                    }
                }
            }
            (_, 0) => u8::between(
                lines(&from[first..], stride, 1),
                self.taps(across),
                HOW,
                out,
            ),
            (0, _) => {
                let lines = lines(&from[BEFORE..], stride, stride);
                u8::between(lines, self.taps(down), HOW, out);
            }
            _ => {
                // the first row and the last have no part in what is summed down
                let mut middle = [[0; N]; REACH];
                let rows = middle[1..N + 6].iter_mut();
                let lines_across = lines(&from[stride..], stride, 1);
                let rows = rows.map(|row| row.as_mut_slice());
                u8::between(lines_across, self.taps(across), HOW, rows);
                let lines = lines(middle.as_flattened(), N, N);
                u8::between(lines, self.taps(down), HOW, out);
            }
        }
    }

    /// The factors in 128ths, those of six samples in the middle.
    fn taps(self, eighths: usize) -> [i16; 8] {
        if self.bilinear {
            let far = eighths as i16 * 16;
            [0, 0, 0, 128 - far, far, 0, 0, 0]
        } else {
            let [a, b, c, d, e, f] = SIXTAP[eighths];
            [0, a, b, c, d, e, f, 0]
        }
    }
}

/// How sums are stored.
const HOW: How = How {
    mean: false,
    depth: 8,
};
