//! Takes away ringing along the direction of each 8 by 8 samples: the constrained directional
//! enhancement filter (7.15 of the specification).

use alloc::vec::Vec;
use core::array;
use core::ops::Range;

use super::cells::Cells;
use super::frame::{Frame, Settings};
use super::header::CdefStrength;
use crate::Error;
use crate::common::crew::each;
use crate::common::grid::Grid;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::picture::{Plane, Rows, filled};
use crate::common::sample::Sample;

/// Stands for a sample out of the frame. So far from all others that it changes nothing.
const NONE: u16 = 1 << 14;
/// Samples around a block that it is filtered by.
const BEFORE: usize = 2;
/// Samples beside the rows of a [`Band`], as many as are read at once.
const BESIDE: usize = 8;

/// How the samples of a block are filtered.
#[derive(Clone, Copy)]
struct Strength {
    primary: i32,
    secondary: i32,
    damping: u32,
    direction: usize,
    /// Whether the primary taps are alike.
    even: bool,
}

/// A row of blocks as it was before the filter, with [`BEFORE`] rows above and below and [`BESIDE`]
/// samples at both sides. What is not in the frame is [`NONE`].
struct Band {
    plane: Plane<u16>,
    /// Samples across and down in the frame.
    size: (usize, usize),
    /// Rows of a block.
    height: usize,
}

impl Band {
    fn new(size: (usize, usize), height: usize) -> Result<Self, Error> {
        let stride = size.0 + 2 * BESIDE;
        Ok(Self {
            plane: Plane {
                samples: filled(stride * (height + 2 * BEFORE), NONE)?,
                stride,
            },
            size,
            height,
        })
    }

    /// Goes to the blocks at `y`. Those above are filtered already, so their rows are kept.
    fn load<S: Sample>(&mut self, part: &Part<'_, S>, y: usize) {
        let (stride, width) = (part.rows.stride, self.size.0);
        self.plane
            .samples
            .copy_within(self.height * self.plane.stride.., 0);
        let is_first = y == part.rows.first;
        let above = part.above.chunks(stride);
        for (at, from) in above.enumerate().filter(|_| is_first) {
            widen(from, self.plane.row_mut(BESIDE, at, width));
        }
        let kept = if is_first { BEFORE } else { 2 * BEFORE };
        let first = y + kept - BEFORE - part.rows.first;
        let from = part.rows.samples.chunks(stride).skip(first);
        let from = from.chain(part.below.chunks(stride));
        let from = from.take(self.size.1.saturating_sub(first + part.rows.first));
        let mut from = from.map(|from| &from[..width]);
        for at in kept..self.height + 2 * BEFORE {
            let out = self.plane.row_mut(BESIDE, at, width);
            match from.next() {
                Some(from) => widen(from, out),
                None => out.fill(NONE),
            }
        }
    }
}

fn widen<S: Sample>(samples: &[S], out: &mut [u16]) {
    for (out, sample) in out.iter_mut().zip(samples) {
        *out = sample.value() as u16;
    }
}

/// Rows of a plane that are filtered by one thread, and two above and below as they were before.
struct Part<'a, S> {
    rows: Rows<'a, S>,
    above: Vec<S>,
    below: Vec<S>,
}

impl<'a, S: Sample> Part<'a, S> {
    fn all(plane: &'a mut Plane<S>, height: usize) -> Vec<Self> {
        let around = BEFORE * plane.stride;
        let rows = plane.samples.chunks(height * plane.stride);
        let ends = rows.map(|rows| {
            let last = rows.len().saturating_sub(around);
            (
                rows[..around.min(rows.len())].to_vec(),
                rows[last..].to_vec(),
            )
        });
        let (firsts, lasts): (Vec<_>, Vec<_>) = ends.unzip();
        let above = [Vec::new()].into_iter().chain(lasts);
        let below = firsts.into_iter().skip(1).chain([Vec::new()]);
        let parts = plane.cut(height, height).into_iter();
        let parts = parts.zip(above.zip(below));
        parts
            .map(|(rows, (above, below))| Self { rows, above, below })
            .collect()
    }
}

/// Filters the `planes` of `frame`.
pub(super) fn filter<S: Sample>(
    settings: &Settings,
    frame: &Frame,
    planes: &mut [Plane<S>],
) -> Result<(), Error> {
    if settings.header.cdef.is_none() {
        return Ok(());
    }
    let threads = settings.threads;
    // units of all planes in each part
    let height = settings.rows.div_ceil(threads).next_multiple_of(16);
    let planes = planes.iter_mut().enumerate();
    let mut planes: Vec<_> = planes
        .map(|(at, plane)| Part::all(plane, (4 * height) >> settings.shifts(at).1).into_iter())
        .collect();
    let jobs = (0..settings.rows).step_by(height).map(|row| {
        let parts: Vec<_> = planes.iter_mut().filter_map(Iterator::next).collect();
        (row..settings.rows.min(row + height), parts)
    });
    let jobs = jobs.collect();
    each(jobs, threads, |(rows, mut parts)| {
        filter_rows(settings, &frame.directional, &frame.cells, rows, &mut parts)
    })?;
    Ok(())
}

/// Filters the blocks in `rows` of units.
fn filter_rows<S: Sample>(
    settings: &Settings,
    sets: &Grid<Option<u8>>,
    cells: &Cells,
    rows: Range<usize>,
    parts: &mut [Part<'_, S>],
) -> Result<(), Error> {
    let Some(cdef) = settings.header.cdef else {
        return Ok(());
    };
    let depth = settings.sequence.depth;
    let bands = parts.iter().enumerate();
    let bands = bands.map(|(at, _)| {
        let (columns, rows) = settings.units(at);
        Band::new((4 * columns, 4 * rows), 8 >> settings.shifts(at).1)
    });
    let mut bands = bands.collect::<Result<Vec<_>, _>>()?;
    for row in rows.step_by(2) {
        for (band, part) in bands.iter_mut().zip(&*parts) {
            band.load(part, row / 2 * band.height);
        }
        for column in (0..settings.columns).step_by(2) {
            let Some(set) = *sets.at(column / 16, row / 16) else {
                continue;
            };
            let skipped = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .all(|(x, y)| cells.at(column + x, row + y).skip);
            let strengths = cdef.strengths[usize::from(set)];
            if skipped || strengths == [CdefStrength::default(); 2] {
                continue;
            }
            let (direction, contrast) = direction(&bands[0].plane, 4 * column, depth);
            for (at, band) in bands.iter().enumerate() {
                let strength = strengths[usize::from(at > 0)];
                let strength = if at == 0 {
                    Strength::of_luma(strength, cdef.damping, depth, direction, contrast)
                } else {
                    let direction = turned(direction, settings.shifts(1));
                    Strength::new(strength, cdef.damping - 1, depth, direction)
                };
                if strength.primary == 0 && strength.secondary == 0 {
                    continue;
                }
                let shifts = settings.shifts(at);
                let block = Block {
                    x: (4 * column) >> shifts.0,
                    y: (4 * row) >> shifts.1,
                    width: 8 >> shifts.0,
                    height: 8 >> shifts.1,
                };
                block.filter(&mut parts[at].rows, band, strength);
            }
        }
    }
    Ok(())
}

/// The direction in chroma that has less samples one way.
fn turned(direction: usize, shifts: (u8, u8)) -> usize {
    match shifts {
        (1, 0) => [7, 0, 2, 4, 5, 6, 6, 6][direction],
        _ => direction,
    }
}

impl Strength {
    fn new(strength: CdefStrength, damping: u8, depth: u8, direction: usize) -> Self {
        let more = depth - 8;
        Self {
            primary: i32::from(strength.primary) << more,
            secondary: i32::from(strength.secondary) << more,
            damping: u32::from(damping + more),
            direction: if strength.primary == 0 { 0 } else { direction },
            even: strength.primary & 1 == 1,
        }
    }

    /// Less where the block has less contrast.
    fn of_luma(
        strength: CdefStrength,
        damping: u8,
        depth: u8,
        direction: usize,
        contrast: u32,
    ) -> Self {
        let mut own = Self::new(strength, damping, depth, direction);
        let by = (contrast >> 6).checked_ilog2().map_or(0, |by| by.min(12));
        own.primary = if contrast == 0 {
            0
        } else {
            (own.primary * (4 + by as i32) + 8) >> 4
        };
        own.even = (own.primary >> (depth - 8)) & 1 == 1;
        own
    }
}

struct Block {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl Block {
    /// The samples around it, from the rows of a [`Band`].
    fn filter<S: Sample>(&self, plane: &mut Rows<'_, S>, band: &Band, strength: Strength) {
        let (width, height) = band.size;
        let is_whole = self.x > 0
            && self.y > 0
            && self.x + self.width < width
            && self.y + self.height < height;
        let has_both = strength.primary > 0 && strength.secondary > 0;
        let taps = Taps::new(strength, band.plane.stride);
        match (has_both, is_whole) {
            // one alone never goes past the samples it goes to
            (false, _) => self.filter_rows::<S, false, false>(plane, band, &taps),
            (true, true) => self.filter_rows::<S, true, false>(plane, band, &taps),
            (true, false) => self.filter_rows::<S, true, true>(plane, band, &taps),
        }
    }

    #[inline(always)]
    fn filter_rows<S: Sample, const LIMITED: bool, const AT_EDGE: bool>(
        &self,
        plane: &mut Rows<'_, S>,
        band: &Band,
        taps: &Taps,
    ) {
        let stride = band.plane.stride;
        let near = &band.plane.samples[..];
        let first = BEFORE * stride + BESIDE + self.x;
        if self.width == 8 {
            for y in 0..self.height {
                let load = |step: isize| {
                    let at = (first + y * stride).wrapping_add_signed(step);
                    near[at..].first_chunk().map_or(Short::zero(), Short::load)
                };
                let done = taps.filter::<LIMITED, AT_EDGE>(load);
                let out = plane.row_mut(self.x, self.y + y, 8);
                if let Some(out) = out.first_chunk_mut() {
                    S::store(done, out);
                }
            }
            return;
        }
        // two rows of 4 at once
        for y in (0..self.height).step_by(2) {
            let load = |step: isize| {
                let at = (first + y * stride).wrapping_add_signed(step);
                let rows = (near[at..].first_chunk(), near[at + stride..].first_chunk());
                match rows {
                    (Some(low), Some(high)) => Short::load_halves(low, high),
                    _ => Short::zero(),
                }
            };
            let done = taps.filter::<LIMITED, AT_EDGE>(load);
            let mut out = [S::default(); 8];
            S::store(done, &mut out);
            for (at, out) in out.as_chunks::<4>().0.iter().enumerate() {
                plane
                    .row_mut(self.x, self.y + y + at, 4)
                    .copy_from_slice(out);
            }
        }
    }
}

/// How much a sample moves another.
#[derive(Clone, Copy)]
struct Tap {
    strength: i16,
    shift: u32,
}

impl Tap {
    fn new(strength: i32, damping: u32) -> Self {
        let by = strength.checked_ilog2().unwrap_or(0);
        Self {
            strength: strength as i16,
            shift: damping.saturating_sub(by).min(15),
        }
    }
}

/// The samples that move one, by where they are from it.
struct Taps {
    primary: Tap,
    secondary: Tap,
    /// How much the near and the far primary ones weigh.
    weights: [i16; 2],
    along: [isize; 2],
    beside: [[isize; 2]; 2],
}

impl Taps {
    fn new(strength: Strength, stride: usize) -> Self {
        /// Rows and columns to the two further samples, for each direction.
        const STEPS: [[(isize, isize); 2]; 8] = [
            [(-1, 1), (-2, 2)],
            [(0, 1), (-1, 2)],
            [(0, 1), (0, 2)],
            [(0, 1), (1, 2)],
            [(1, 1), (2, 2)],
            [(1, 0), (2, 1)],
            [(1, 0), (2, 0)],
            [(1, 0), (2, -1)],
        ];
        let steps = |direction: usize| {
            STEPS[direction & 7].map(|(down, across)| down * stride.cast_signed() + across)
        };
        Self {
            primary: Tap::new(strength.primary, strength.damping),
            secondary: Tap::new(strength.secondary, strength.damping),
            weights: if strength.even { [3, 3] } else { [4, 2] },
            along: steps(strength.direction),
            beside: [steps(strength.direction + 2), steps(strength.direction + 6)],
        }
    }

    /// Eight samples, given those that `load` finds a step away. They stay between the ones around
    /// them if `LIMITED`, of which some are [`NONE`] if `AT_EDGE`.
    #[inline(always)]
    fn filter<const LIMITED: bool, const AT_EDGE: bool>(
        &self,
        load: impl Fn(isize) -> Short,
    ) -> Short {
        let from = load(0);
        let (mut least, mut most) = (from, from);
        let mut pull = |step: isize, tap: Tap| {
            let [before, after] = [load(-step), load(step)];
            if LIMITED {
                for near in [before, after] {
                    least = least.least(near);
                    let near = if AT_EDGE {
                        Short::all(NONE.cast_signed() - 1)
                            .above(near)
                            .pick(near, from)
                    } else {
                        near
                    };
                    most = most.most(near);
                }
            }
            let before = before.pull(from, tap.strength, tap.shift);
            before.plus(after.pull(from, tap.strength, tap.shift))
        };
        let mut sum = Short::zero();
        for far in 0..2 {
            if self.primary.strength > 0 {
                sum = sum.plus(pull(self.along[far], self.primary).times(self.weights[far]));
            }
            if self.secondary.strength > 0 {
                let [first, second] = self.beside.map(|steps| pull(steps[far], self.secondary));
                sum = sum.plus(first.plus(second).times(2 - far as i16));
            }
        }
        let by = sum.plus(sum.right::<15>()).plus(Short::all(8)).right::<4>();
        let done = from.plus(by);
        if LIMITED {
            done.within(least, most)
        } else {
            done
        }
    }
}

/// The direction lines have in 8 by 8 samples of a band of luma, and how much they stand out.
fn direction(band: &Plane<u16>, x: usize, depth: u8) -> (usize, u32) {
    // 840 over how many samples a line has
    const SHARES: [i32; 9] = [0, 840, 420, 280, 210, 168, 140, 120, 105];
    let sums = sums(array::from_fn(|row| {
        let samples = band.row(BESIDE + x, BEFORE + row, 8);
        let samples = samples.first_chunk().map_or(Short::zero(), Short::load);
        let samples = match depth {
            8 => samples,
            10 => samples.right::<2>(),
            _ => samples.right::<4>(),
        };
        samples.minus(Short::all(128))
    }));
    let mut costs = [0; 8];
    for (at, (cost, sums)) in costs.iter_mut().zip(&sums).enumerate() {
        let square = |at: usize| i32::from(sums[at]) * i32::from(sums[at]);
        *cost = match at {
            2 | 6 => (0..8).map(square).sum::<i32>() * SHARES[8],
            0 | 4 => {
                let ends = (0..7).map(|at| (square(at) + square(14 - at)) * SHARES[at + 1]);
                ends.sum::<i32>() + square(7) * SHARES[8]
            }
            _ => {
                let ends = (0..3).map(|at| (square(at) + square(10 - at)) * SHARES[2 * at + 2]);
                ends.sum::<i32>() + (3..8).map(square).sum::<i32>() * SHARES[8]
            }
        };
    }
    let mut best = 0;
    for at in 1..8 {
        if costs[at] > costs[best] {
            best = at;
        }
    }
    let contrast = (costs[best] - costs[(best + 4) & 7]) >> 10;
    (best, contrast as u32)
}

/// The sums of 8 by 8 samples along each line, for each direction.
fn sums(rows: [Short; 8]) -> [[i16; 16]; 8] {
    /// Moves each line one place further than the one before.
    #[inline(always)]
    fn slanted<const N: usize>(lines: [Short; N]) -> [i16; 16] {
        let mut sums = [Short::zero(); 2];
        for (at, line) in lines.into_iter().enumerate() {
            let [first, second] = line.moved(at);
            sums = [sums[0].plus(first), sums[1].plus(second)];
        }
        stored(sums)
    }
    #[inline(always)]
    fn stored(sums: [Short; 2]) -> [i16; 16] {
        let mut out = [0; 16];
        for (sum, out) in sums.into_iter().zip(out.as_chunks_mut().0) {
            let mut samples = [0; 8];
            sum.store(&mut samples);
            *out = samples.map(u16::cast_signed);
        }
        out
    }
    let all = |lines: [Short; 8]| {
        let sum = lines.into_iter().fold(Short::zero(), Short::plus);
        stored([sum, Short::zero()])
    };
    let turned = rows.map(Short::reversed);
    let [a, b, c, d, e, f, g, h] = rows;
    let two = [a.plus(b), c.plus(d), e.plus(f), g.plus(h)];
    let [a, b, c, d] = two;
    [
        slanted(rows),
        slanted(rows.map(Short::paired)),
        all(Short::turned(rows)),
        slanted(turned.map(Short::paired)),
        slanted(turned),
        slanted([d, c, b, a]),
        all(rows),
        slanted(two),
    ]
}
