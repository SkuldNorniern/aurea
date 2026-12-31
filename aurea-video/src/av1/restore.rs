//! Restores what quantizing took, unit by unit (7.17 of the specification).

use alloc::vec::Vec;

use super::frame::{Settings, Unit};
use crate::Error;
use crate::common::crew::each;
use crate::common::grid::Grid;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::picture::{Plane, Rows, filled};
use crate::common::sample::Sample;

/// Samples around a part its filters read.
const AROUND: usize = 3;
/// Most samples of a part: one and a half units across, 64 down.
const WIDEST: usize = 384;
const HIGHEST: usize = 64;
/// Samples in a row of the buffers, with those around it.
const STRIDE: usize = WIDEST + 2 * AROUND + 2;

/// Of the self guided filter: how strong its passes are, 0 without one.
const GUIDES: [[u32; 2]; 16] = [
    [12, 4],
    [15, 6],
    [18, 8],
    [21, 9],
    [24, 10],
    [29, 11],
    [36, 12],
    [45, 13],
    [56, 14],
    [68, 15],
    [0, 5],
    [0, 8],
    [0, 11],
    [0, 14],
    [30, 0],
    [75, 0],
];

/// Whether the self guided filter of `set` has the pass `at`.
pub(super) fn has_pass(set: usize, at: usize) -> bool {
    GUIDES[set][at] > 0
}

/// Restores `planes`, which were `before` before the directional filter.
pub(super) fn restore<S: Sample>(
    settings: &Settings,
    units: &[Grid<Unit>; 3],
    before: &[Plane<S>],
    planes: &mut [Plane<S>],
) -> Result<(), Error> {
    let Some(restoration) = &settings.header.restoration else {
        return Ok(());
    };
    let threads = settings.threads;
    for (at, before) in before.iter().enumerate() {
        let units = &units[at];
        if units.values.iter().all(|&unit| unit == Unit::None) {
            continue;
        }
        let size = settings.size(at);
        let down = settings.shifts(at).1;
        let from = planes[at].clone();
        // rows of 64 of luma, 8 higher than those of blocks
        let stripes = Stripes {
            settings,
            units,
            unit: restoration.units[at] as usize,
            before,
            from: &from,
            size,
            height: HIGHEST >> down,
            offset: 8 >> down,
        };
        let count = size.1.div_ceil(stripes.height * threads).max(1);
        let rows = count * stripes.height;
        let jobs = planes[at].cut(rows - stripes.offset, rows);
        each(jobs, threads, |mut rows| stripes.restore(&mut rows))?;
    }
    Ok(())
}

/// What is known about the rows of a plane that are restored together.
struct Stripes<'a, S> {
    settings: &'a Settings,
    units: &'a Grid<Unit>,
    /// Samples along a unit.
    unit: usize,
    before: &'a Plane<S>,
    from: &'a Plane<S>,
    size: (usize, usize),
    height: usize,
    /// How much less the first one has.
    offset: usize,
}

impl<S: Sample> Stripes<'_, S> {
    /// Restores `rows`, which start with a stripe and end with one or the plane.
    fn restore(&self, rows: &mut Rows<'_, S>) -> Result<(), Error> {
        let mut buffers = Buffers::new()?;
        let (width, height) = self.size;
        let bottom = height.min(rows.first + rows.samples.len() / rows.stride);
        let first = (rows.first + self.offset) / self.height;
        for number in first.. {
            let end = (number + 1) * self.height - self.offset;
            let top = end.saturating_sub(self.height);
            if top >= bottom {
                break;
            }
            let part = Part {
                before: self.before,
                from: self.from,
                size: self.size,
                rows: [top, end.min(height)],
                stripe: [end as isize - self.height as isize, end as isize],
            };
            let units = self.units;
            let row = (number * self.height / self.unit).min(units.rows() - 1);
            for column in 0..units.columns {
                let left = column * self.unit;
                let right = if column + 1 == units.columns {
                    width
                } else {
                    left + self.unit
                };
                let unit = *units.at(column, row);
                if unit != Unit::None {
                    part.load(&mut buffers, [left, right]);
                    buffers.filter(unit, self.settings, rows, (left, top));
                }
            }
        }
        Ok(())
    }
}

/// Rows that are restored together.
struct Part<'a, S> {
    before: &'a Plane<S>,
    from: &'a Plane<S>,
    size: (usize, usize),
    rows: [usize; 2],
    /// The same rows where they would go on out of the plane.
    stripe: [isize; 2],
}

impl<S: Sample> Part<'_, S> {
    /// Takes the samples between two columns, and those around them.
    fn load(&self, buffers: &mut Buffers, [left, right]: [usize; 2]) {
        let [top, bottom] = self.rows;
        (buffers.width, buffers.height) = (right - left, bottom - top);
        let around = AROUND as isize;
        let last = self.size.1 as isize - 1;
        let [first, end] = self.stripe;
        for (at, out) in (top as isize - around..bottom as isize + around)
            .zip(buffers.samples.as_chunks_mut::<STRIDE>().0)
        {
            let row = at.clamp(0, last);
            // beyond the stripe two rows from before the directional filter
            let (plane, row) = if row < first {
                (self.before, row.max(first - 2))
            } else if row >= end {
                (self.before, row.min(end + 1))
            } else {
                (self.from, row)
            };
            let inside = left.min(AROUND);
            let seen = (right + AROUND).min(self.size.0);
            let from = plane.row(left - inside, row as usize, seen + inside - left);
            let out = &mut out[..right - left + 2 * AROUND];
            let (start, rest) = out.split_at_mut(AROUND - inside);
            start.fill(from[0].value() as u16);
            let (middle, rest) = rest.split_at_mut(from.len());
            for (out, from) in middle.iter_mut().zip(from) {
                *out = from.value() as u16;
            }
            rest.fill(from[from.len() - 1].value() as u16);
        }
    }
}

struct Buffers {
    width: usize,
    height: usize,
    /// The samples, [`AROUND`] more on each side.
    samples: Vec<u16>,
    /// Of the Wiener filter: rows filtered across.
    across: Vec<u16>,
    /// Of the self guided filter: a factor for each sample and what is added, one more on each
    /// side, then what each pass gives.
    factors: Vec<u32>,
    sums: Vec<u32>,
    passes: [Vec<i32>; 2],
}

impl Buffers {
    fn new() -> Result<Self, Error> {
        let rows = HIGHEST + 2 * AROUND;
        Ok(Self {
            width: 0,
            height: 0,
            samples: filled(STRIDE * rows, 0)?,
            across: filled(STRIDE * rows, 0)?,
            factors: filled(STRIDE * rows, 0)?,
            sums: filled(STRIDE * rows, 0)?,
            passes: [filled(STRIDE * HIGHEST, 0)?, filled(STRIDE * HIGHEST, 0)?],
        })
    }

    fn filter<S: Sample>(
        &mut self,
        unit: Unit,
        settings: &Settings,
        out: &mut Rows<'_, S>,
        at: (usize, usize),
    ) {
        let depth = settings.sequence.depth;
        match unit {
            Unit::None => {}
            Unit::Wiener([down, across]) => self.wiener(whole(down), whole(across), depth, out, at),
            Unit::SelfGuided { set, weights } => {
                let guides = GUIDES[set];
                if guides[0] > 0 {
                    self.guide::<2>(guides[0], depth);
                }
                if guides[1] > 0 {
                    self.guide::<1>(guides[1], depth);
                }
                self.mix(guides, weights, settings.most(), out, at);
            }
        }
    }

    fn wiener<S: Sample>(
        &mut self,
        down: [i16; 7],
        across: [i16; 7],
        depth: u8,
        out: &mut Rows<'_, S>,
        (x, y): (usize, usize),
    ) {
        let (first, second) = if depth == 12 { (5, 9) } else { (3, 11) };
        let offset = 1_i16 << (u32::from(depth) + 6 - first);
        // one below the end may be the largest value there is
        let end = i32::from(offset) * 4 - 1 - i32::from(offset);
        let (least, most) = (Short::all(-offset), Short::all(end as i16));
        // the steps are for eight at once, and what is over does not matter
        let width = self.width.next_multiple_of(8);
        let rows = self.samples.as_chunks::<STRIDE>().0.iter();
        let lines = self.across.as_chunks_mut::<STRIDE>().0;
        for (from, to) in rows.zip(lines).take(self.height + 6) {
            let near = [0, 1, 2, 3, 4, 5, 6].map(|at| from[at..at + width].as_chunks().0);
            for (at, to) in to[..width].as_chunks_mut().0.iter_mut().enumerate() {
                let sum = weigh(near.map(|near| Short::load(&near[at])), across, first);
                sum.within(least, most).store(to);
            }
        }
        let most = Short::all((1 << depth) - 1);
        for row in 0..self.height {
            let near = [0, 1, 2, 3, 4, 5, 6]
                .map(|at| self.across[(row + at) * STRIDE..][..width].as_chunks().0);
            let to = out.row_mut(x, y + row, self.width);
            for (at, to) in to.chunks_mut(8).enumerate() {
                let sum = weigh(near.map(|near| Short::load(&near[at])), down, second);
                let mut samples = [S::default(); 8];
                S::store(sum.within(Short::zero(), most), &mut samples);
                to.copy_from_slice(&samples[..to.len()]);
            }
        }
    }

    /// A pass of the self guided filter over squares `R` samples each way.
    fn guide<const R: usize>(&mut self, strength: u32, depth: u8) {
        // the wide pass has only every other row of squares
        let every = R;
        let more = u32::from(depth - 8);
        for row in (0..self.height + 2).step_by(every) {
            self.measure::<R>(row, strength, more);
        }
        for row in 0..self.height {
            self.apply::<R>(row);
        }
    }

    /// Measures the square around each sample of a row, the first of them the one before.
    fn measure<const R: usize>(&mut self, row: usize, strength: u32, more: u32) {
        let count = ((2 * R + 1) * (2 * R + 1)) as u32;
        let scaled = count * count * strength;
        let scale = ((1 << 20) + scaled / 2) / scaled;
        let share = ((1 << 12) + count / 2) / count;
        let width = self.width + 2;
        // sums down, then across
        let mut squares = [0_u32; STRIDE];
        let mut sums = [0_u32; STRIDE];
        let len = width + 2 * R;
        let first = row + AROUND - 1 - R;
        let left = AROUND - 1 - R;
        for row in first..=first + 2 * R {
            let from = &self.samples[row * STRIDE + left..][..len];
            for ((&sample, square), sum) in from.iter().zip(&mut squares).zip(&mut sums) {
                let sample = u32::from(sample);
                *square += sample * sample;
                *sum += sample;
            }
        }
        let factors = &mut self.factors[row * STRIDE..][..width];
        let added = &mut self.sums[row * STRIDE..][..width];
        for at in 0..width {
            let (mut square, mut sum) = (0, 0);
            for near in at..=at + 2 * R {
                square += squares[near];
                sum += sums[near];
            }
            let half = (1 << more) >> 1;
            let square = (square + ((half * half) << 1)) >> (2 * more);
            let mean = (sum + half) >> more;
            let spread = (square * count).saturating_sub(mean * mean);
            let level = (spread * scale + (1 << 19)) >> 20;
            let factor = FACTORS[level.min(255) as usize];
            factors[at] = factor.into();
            added[at] = ((256 - u32::from(factor)) * sum * share + (1 << 11)) >> 12;
        }
    }

    /// Weighs what was measured around each sample of a row.
    fn apply<const R: usize>(&mut self, row: usize) {
        let width = self.width;
        let rows = |values: &[u32], row: usize| -> [u32; STRIDE] {
            let mut out = [0; STRIDE];
            let from = &values[row * STRIDE..][..width + 2];
            // the outer ones, then the middle, 5 and 6 or 3 and 4 times
            let (outer, middle) = if R == 2 { (5, 6) } else { (3, 4) };
            for (at, out) in out[..width].iter_mut().enumerate() {
                *out = outer * (from[at] + from[at + 2]) + middle * from[at + 1];
            }
            out
        };
        let sum = |values: &[u32]| -> [u32; STRIDE] {
            let mut out = rows(values, row + 1);
            if R == 2 {
                if row % 2 == 1 {
                    return out;
                }
                out = rows(values, row);
                let below = rows(values, row + 2);
                for (out, below) in out.iter_mut().zip(below) {
                    *out += below;
                }
                return out;
            }
            // 4 for all of the middle row
            let from = &values[(row + 1) * STRIDE..][..width + 2];
            for (at, out) in out[..width].iter_mut().enumerate() {
                *out += from[at] + from[at + 2];
            }
            for other in [rows(values, row), rows(values, row + 2)] {
                for (out, other) in out.iter_mut().zip(other) {
                    *out += other;
                }
            }
            out
        };
        let (factors, added) = (sum(&self.factors), sum(&self.sums));
        let shift = if R == 2 && row % 2 == 1 { 8 } else { 9 };
        let from = &self.samples[(row + AROUND) * STRIDE + AROUND..][..width];
        let out = &mut self.passes[2 - R][row * STRIDE..][..width];
        for (at, out) in out.iter_mut().enumerate() {
            let value = factors[at] * u32::from(from[at]) + added[at];
            *out = ((value + (1 << (shift - 1))) >> shift) as i32;
        }
    }

    /// Weighs the samples and both passes.
    fn mix<S: Sample>(
        &self,
        guides: [u32; 2],
        weights: [i32; 2],
        most: i32,
        out: &mut Rows<'_, S>,
        (x, y): (usize, usize),
    ) {
        let last = 128 - weights[0] - weights[1];
        let first = if guides[0] > 0 { weights[0] } else { 0 };
        let second = if guides[1] > 0 { last } else { 0 };
        for row in 0..self.height {
            let from = &self.samples[(row + AROUND) * STRIDE + AROUND..][..self.width];
            let [wide, narrow] = [0, 1].map(|at| &self.passes[at][row * STRIDE..][..self.width]);
            let to = out.row_mut(x, y + row, self.width);
            for (at, to) in to.iter_mut().enumerate() {
                let sample = i32::from(from[at]) << 4;
                // all three weigh 128
                let more = first * (wide[at] - sample) + second * (narrow[at] - sample);
                let value = (sample * 128 + more + (1 << 10)) >> 11;
                *to = S::of(value.clamp(0, most));
            }
        }
    }
}

/// All seven taps from the first three. They add up to 128.
fn whole(taps: [i32; 3]) -> [i16; 7] {
    let [a, b, c] = taps.map(|tap| tap as i16);
    [a, b, c, 128 - 2 * (a + b + c), c, b, a]
}

/// The sum of seven times their taps, without the lowest `shift` bits, rounded.
#[inline(always)]
fn weigh([a, b, c, d, e, f, g]: [Short; 7], taps: [i16; 7], shift: u32) -> Short {
    let [ta, tb, tc, td, te, tf, tg] = taps;
    let lanes = [a, b, c, d, e, f, g, Short::zero()];
    Short::weigh_8(lanes, [ta, tb, tc, td, te, tf, tg, 0], shift)
}

/// How much of a sample stays, in 256ths, by how much its square spreads.
static FACTORS: [u16; 256] = {
    let mut factors = [0; 256];
    let mut at = 0;
    while at < 256 {
        factors[at] = match at {
            0 => 1,
            255 => 256,
            _ => ((at << 8) + at / 2) / (at + 1),
        } as u16;
        at += 1;
    }
    factors
};
