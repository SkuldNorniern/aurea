//! Changes samples by what they are or by their neighbors (8.7.3 of the specification).

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

use alloc::vec;
use alloc::vec::Vec;
use core::array;

use super::super::map::{Change, Offsets};
use super::super::paint::{Rows, put};
use super::super::wave::Read;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use crate::common::avx2;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::sample::Sample;
use crate::frame::Planes;

/// A sample before each row, and room for whole lanes after it.
const BEFORE: usize = 1;
const AROUND: usize = BEFORE + 8;

/// The samples at the edges between rows of tree units, as they are before.
pub(in crate::h265) struct Borders<S> {
    /// For each plane and row the first and the last samples, one row after the other.
    planes: [Vec<S>; 3],
}

impl<S: Sample> Borders<S> {
    pub(in crate::h265) fn new(read: &Read<'_>, out: &Planes<S>) -> Self {
        let rows = read.units().1;
        let planes = array::from_fn(|plane| {
            let (samples, stride) = out.plane(plane);
            let height = read.unit(plane).1;
            let mut borders = Vec::with_capacity(2 * rows * stride);
            for row in 0..rows {
                let last = ((row + 1) * height).min(read.size(plane).1) - 1;
                for y in [row * height, last] {
                    borders.extend_from_slice(&samples[y * stride..][..stride]);
                }
            }
            borders
        });
        Self { planes }
    }

    /// The first or the last samples of a row of tree units.
    fn of(&self, plane: usize, row: usize, is_last: bool, stride: usize) -> &[S] {
        &self.planes[plane][(2 * row + usize::from(is_last)) * stride..][..stride]
    }
}

/// Whether samples may be looked at in the units around one: at the left, the same and the right, of
/// the row above, the same and the one below.
type Around = [[bool; 3]; 3];

fn around(read: &Read<'_>, (column, row): (usize, usize)) -> Around {
    let (columns, rows) = read.units();
    let units = &read.map.units;
    let own = row * columns + column;
    let settings = &read.slices[0].settings;
    let tiles = &read.slices[0].order.tiles;
    array::from_fn(|down| {
        array::from_fn(|across| {
            let (x, y) = (column + across, row + down);
            if x == 0 || y == 0 || x > columns || y > rows {
                return false;
            }
            let other = (y - 1) * columns + x - 1;
            let slices = [own, other].map(|at| units[at].slice);
            // the later one tells
            let later = &read.slices[slices[0].max(slices[1]) as usize];
            (slices[0] == slices[1] || later.header.across)
                && (settings.smooths_tiles || tiles[own] == tiles[other])
        })
    })
}

/// Changes a row of tree units.
pub(in crate::h265) fn change<S: Sample>(
    read: &Read<'_>,
    (plane, row): (usize, usize),
    rows: &mut Rows<'_, S>,
    borders: &Borders<S>,
) {
    let columns = read.units().0;
    let units = &read.map.units[row * columns..][..columns];
    if units
        .iter()
        .all(|unit| unit.offsets[plane].change == Change::None)
    {
        return;
    }
    let width = read.size(plane).0;
    let side = read.unit(plane).0;
    let has_kept =
        read.slices[0].settings.has_lossless || read.sequence.raw.is_some_and(|raw| raw.is_kept);
    let arounds: Vec<_> = (0..columns)
        .map(|column| around(read, (column, row)))
        .collect();
    let mut lines: [Vec<S>; 3] = array::from_fn(|_| vec![S::default(); width + AROUND]);
    let stride = rows.stride;
    let height = rows.samples.len() / stride;
    if row > 0 {
        lines[0][BEFORE..][..width].copy_from_slice(borders.of(plane, row - 1, true, stride));
    }
    lines[1][BEFORE..][..width].copy_from_slice(&rows.samples[..width]);
    for y in 0..height {
        let is_last = y + 1 == height;
        if !is_last {
            lines[2][BEFORE..][..width].copy_from_slice(&rows.samples[(y + 1) * stride..][..width]);
        } else if row + 1 < read.units().1 {
            lines[2][BEFORE..][..width].copy_from_slice(borders.of(plane, row + 1, false, stride));
        }
        let out = &mut rows.samples[y * stride..][..width];
        for (column, (unit, out)) in units.iter().zip(out.chunks_mut(side)).enumerate() {
            let line = Line {
                near: lines.each_ref().map(|line| &line[column * side..]),
                depth: read.sequence.depth(plane),
                around: &arounds[column],
                is_first: y == 0,
                is_last,
            };
            line.change(unit.offsets[plane], out);
        }
        if has_kept {
            keep(read, (plane, rows.first + y), &lines[1][BEFORE..], out);
        }
        lines.rotate_left(1);
    }
}

/// Puts back the samples of a row in blocks that stay as they are.
fn keep<S: Sample>(read: &Read<'_>, (plane, y): (usize, usize), was: &[S], out: &mut [S]) {
    let (across, down) = read.sequence.shifts(plane);
    for (x, (out, was)) in out.iter_mut().zip(was).enumerate() {
        if read.map.cell((x << across) / 4, (y << down) / 4).is_kept {
            *out = *was;
        }
    }
}

/// Adds to the samples of four bands of 32.
fn bands<S: Sample>(out: &mut [S], (start, values): (u8, [i16; 4]), depth: u8) {
    let mut by = [0; 32];
    for (at, value) in values.into_iter().enumerate() {
        by[(usize::from(start) + at) & 31] = i32::from(value);
    }
    let most = i32::from(S::most(depth));
    for out in out {
        let value = out.value();
        let band = (value >> (depth - 5)) as usize & 31;
        *out = S::of((value + by[band]).clamp(0, most));
    }
}

/// Adds to samples that are below or above both neighbors, or one and as the other.
#[inline]
fn edges<S: Sample>(out: &mut [S], [before, own, after]: [&[S]; 3], values: [i16; 4], depth: u8) {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    if avx2::is_there()
        && let Some(out) = S::bytes_mut(out)
        && let (Some(before), Some(own), Some(after)) =
            (S::bytes(before), S::bytes(own), S::bytes(after))
    {
        // SAFETY: AVX2 is there.
        #[allow(unsafe_code)]
        unsafe {
            x86::edges(out, [before, own, after], values);
        }
        return;
    }
    let [low, less, more, high] = values.map(<Short as Samples>::all);
    let most = <Short as Samples>::all(S::most(depth).cast_signed());
    let (none, one) = (<Short as Lane>::zero(), <Short as Samples>::all(1));
    let lane = |samples: &[S], at: usize| samples[at..].first_chunk().map_or(none, S::load);
    for (at, out) in out.chunks_mut(8).enumerate() {
        let own = lane(own, 8 * at);
        // all bits are -1
        let sign = |other: Short| other.above(own).minus(own.above(other));
        let sum = sign(lane(before, 8 * at)).plus(sign(lane(after, 8 * at)));
        let above = sum.above(one).pick(high, more);
        let below = none.minus(one).above(sum).pick(low, less);
        let by = sum
            .above(none)
            .pick(above, none.above(sum).pick(below, none));
        put(own.plus(by).within(none, most), out);
    }
}

/// A row of samples in a unit.
struct Line<'a, S> {
    /// The samples above, its own and those below as they were, from the one at the left on.
    near: [&'a [S]; 3],
    depth: u8,
    around: &'a Around,
    is_first: bool,
    is_last: bool,
}

impl<S: Sample> Line<'_, S> {
    fn change(&self, Offsets { change, values }: Offsets, out: &mut [S]) {
        match change {
            Change::None => {}
            Change::Band(start) => bands(out, (start, values), self.depth),
            Change::Edge(direction) => {
                let (x, up) = Change::STEPS[usize::from(direction)];
                let [above, own, below] = self.near;
                let [before, after] = if up == 0 { [own, own] } else { [above, below] };
                let near = [
                    &before[(1 + x) as usize..],
                    &own[1..],
                    &after[(1 - x) as usize..],
                ];
                edges(out, near, values, self.depth);
                self.restore(out, (x, up));
            }
        }
    }

    /// Puts back the samples whose neighbors may not be looked at.
    /// `x` and `up` tell where the neighbor before is.
    fn restore(&self, out: &mut [S], (x, up): (isize, isize)) {
        let own = &self.near[1][BEFORE..];
        // the units of the neighbors before and after the samples at one end, or between them
        let is_there = |is_left: bool, is_right: bool| {
            [(x, up), (-x, -up)].into_iter().all(|(x, y)| {
                let across = match x {
                    -1 if is_left => 0,
                    1 if is_right => 2,
                    _ => 1,
                };
                let down = match y {
                    -1 if self.is_first => 0,
                    1 if self.is_last => 2,
                    _ => 1,
                };
                self.around[down][across]
            })
        };
        let last = out.len() - 1;
        if !is_there(false, false) {
            out[1..last].copy_from_slice(&own[1..last]);
        }
        if !is_there(true, false) {
            out[0] = own[0];
        }
        if !is_there(false, true) {
            out[last] = own[last];
        }
    }
}
