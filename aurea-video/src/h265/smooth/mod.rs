//! Smooths the edges between blocks (8.7.2 of the specification).

mod filter;
pub(super) mod offsets;

use self::filter::{Limits, chroma, luma};
use super::paint::{Rows, put};
use super::tables::CHROMA_QUANTIZERS;
use super::wave::Read;
use crate::common::lane::{Lane, Short};
use crate::common::layout::Chroma;
use crate::common::sample::Sample;

/// How far samples may be from a line, by the quantizer.
#[rustfmt::skip]
const BETA: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    16, 17, 18, 20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40, 42, 44, 46, 48, 50, 52, 54, 56,
    58, 60, 62, 64,
];
/// How much they are changed.
#[rustfmt::skip]
const MOVES: [u8; 54] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 9, 10, 11, 13, 14, 16, 18, 20, 22, 24,
];

/// The edges of a picture that was read.
#[derive(Clone, Copy)]
pub(super) struct Edges<'a> {
    pub(super) read: Read<'a>,
}

impl Edges<'_> {
    pub(super) fn are_there(&self) -> bool {
        let mut slices = self.read.slices.iter();
        slices.any(|slice| !slice.header.smoothing.is_off)
    }

    /// The limits for the samples on both sides of an edge. Places are in units of 4 samples of luma.
    #[inline(always)]
    fn limits(&self, plane: usize, before: (usize, usize), own: (usize, usize), by: u8) -> Limits {
        let map = self.read.map;
        let slice = match self.read.slices {
            [slice] => slice,
            slices => &slices[map.unit(own.0, own.1).slice as usize],
        };
        let [p, q] = [before, own].map(|(x, y)| map.cell(x, y));
        let mean = (i32::from(p.quantizer) + i32::from(q.quantizer) + 1) >> 1;
        let [beta, moves] = slice.header.smoothing.offsets.map(i32::from);
        let up = self.read.sequence.depth(plane) - 8;
        let mean = match plane.checked_sub(1) {
            None => mean,
            Some(at) => {
                let value = mean + slice.settings.chroma_quantizers[at];
                match self.read.sequence.chroma {
                    Chroma::Quarter if value > 43 => value - 6,
                    Chroma::Quarter if value >= 30 => CHROMA_QUANTIZERS[value as usize - 30],
                    _ => value.min(51),
                }
            }
        };
        let moves = (mean + 2 * (i32::from(by) - 1) + moves).clamp(0, 53);
        Limits {
            beta: i16::from(BETA[(mean + beta).clamp(0, 51) as usize]) << up,
            moves: i16::from(MOVES[moves as usize]) << up,
            keeps: [p.is_kept, q.is_kept],
        }
    }

    /// The limits for eight lines across an edge, in pairs. `by` tells how much each is smoothed, and
    /// `of` gives the limits of one.
    #[inline(always)]
    fn pairs(
        plane: usize,
        by: [u8; 4],
        of: impl Fn(usize, u8) -> Limits,
    ) -> Option<[Option<Limits>; 4]> {
        // chroma only where a block is intra
        let least = u8::from(plane > 0);
        if by[0] | by[1] | by[2] | by[3] <= least {
            return None;
        }
        Some([0, 1, 2, 3].map(|pair| (by[pair] > least).then(|| of(pair, by[pair]))))
    }

    /// Smooths the edges between columns in some rows.
    pub(super) fn across<S: Sample>(&self, plane: usize, rows: &mut Rows<'_, S>) {
        let map = self.read.map;
        let (across, down) = self.read.sequence.shifts(plane);
        let width = self.read.size(plane).0;
        let height = rows.samples.len() / rows.stride;
        let depth = self.read.sequence.depth(plane);
        let columns = map.columns / 2;
        // rows of samples in a unit of 4 of luma
        let unit = 4 >> down;
        for y in (0..height).step_by(8) {
            // for each pair of lines
            let units = [0, 2, 4, 6].map(|line| (rows.first + y + line) / unit);
            let there = [0, 2, 4, 6].map(|line| {
                let units = map
                    .across
                    .chunks(columns)
                    .skip((rows.first + y + line) / unit);
                units
                    .take(usize::from(y + line < height))
                    .next()
                    .unwrap_or(&[])
            });
            for x in (8..width).step_by(8) {
                let column = (x << across) / 4;
                let by = there.map(|by| by.get(column / 2).copied().unwrap_or(0));
                let limits = Self::pairs(plane, by, |pair, by| {
                    let y = units[pair];
                    self.limits(plane, (column - 1, y), (column, y), by)
                });
                let Some(limits) = limits else {
                    continue;
                };
                let samples = &mut rows.samples[y * rows.stride + x - 4..];
                let mut lanes = Lane::turned(load(samples, rows.stride));
                if smooth(plane, &mut lanes, limits, depth) {
                    store(&Lane::turned(lanes), samples, rows.stride);
                }
            }
        }
    }

    /// Smooths the edges between rows in some rows, with those that belong to the edges.
    pub(super) fn down<S: Sample>(&self, plane: usize, rows: &mut Rows<'_, S>) {
        let map = self.read.map;
        let (across, down) = self.read.sequence.shifts(plane);
        let width = self.read.size(plane).0;
        let depth = self.read.sequence.depth(plane);
        let end = rows.first + rows.samples.len() / rows.stride;
        // samples in a unit of 4 of luma, and the rows on each side that are looked at
        let (unit, near) = (4 >> across, if plane == 0 { 4 } else { 2 });
        for y in (rows.first.next_multiple_of(8).max(8)..end).step_by(8) {
            let at = rows.at(0, y - near);
            let row = (y << down) / 4;
            let there = &map.down[row / 2 * map.columns..][..map.columns];
            for (x, there) in (0..width).step_by(8).zip(there.chunks(8 / unit)) {
                // for each pair of lines
                let by = [0, 2, 4, 6].map(|line| there.get(line / unit).copied().unwrap_or(0));
                let limits = Self::pairs(plane, by, |pair, by| {
                    let column = (x + 2 * pair) / unit;
                    self.limits(plane, (column, row - 1), (column, row), by)
                });
                let Some(limits) = limits else {
                    continue;
                };
                let samples = &mut rows.samples[at + x..];
                let mut lanes = load(samples, rows.stride);
                if near == 2 {
                    lanes.rotate_right(2);
                }
                if smooth(plane, &mut lanes, limits, depth) {
                    // the outer ones stay
                    let first = 5 - near;
                    let samples = &mut samples[rows.stride..];
                    store(&lanes[first..8 - first], samples, rows.stride);
                }
            }
        }
    }
}

#[inline(always)]
fn smooth(plane: usize, lanes: &mut [Short; 8], limits: [Option<Limits>; 4], depth: u8) -> bool {
    if plane == 0 {
        luma(lanes, [limits[0], limits[2]], depth)
    } else {
        chroma(lanes, limits, depth);
        true
    }
}

/// Eight samples of eight rows, or fewer at the end of a plane.
#[inline(always)]
fn load<S: Sample>(samples: &[S], stride: usize) -> [Short; 8] {
    let mut lanes = [Short::zero(); 8];
    for (lane, row) in lanes.iter_mut().zip(samples.chunks(stride)) {
        *lane = if let Some(row) = row.first_chunk() {
            S::load(row)
        } else {
            let mut whole = [S::default(); 8];
            whole[..row.len()].copy_from_slice(row);
            S::load(&whole)
        };
    }
    lanes
}

#[inline(always)]
fn store<S: Sample>(lanes: &[Short], samples: &mut [S], stride: usize) {
    for (lane, row) in lanes.iter().zip(samples.chunks_mut(stride)) {
        put(*lane, row);
    }
}
