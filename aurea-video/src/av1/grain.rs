//! Puts film grain on a picture (7.18.3 of the specification).

use alloc::vec::Vec;

use super::header::{ChromaGrain, FilmGrain, FrameHeader, GrainPoint};
use super::sequence::Sequence;
use super::tables::NOISE;
use crate::Error;
use crate::common::picture::{Plane, filled};
use crate::common::sample::Sample;

/// Samples of a patch of noise, and across each piece cut from it.
const PATCH: (usize, usize) = (82, 73);
const PIECE: usize = 32;
/// More samples each piece has, laid over the next.
const OVER: usize = 2;

/// The numbers noise is picked by.
struct Random(u16);

impl Random {
    fn next(&mut self, bits: u32) -> usize {
        let old = self.0;
        let bit = (old ^ old >> 1 ^ old >> 3 ^ old >> 12) & 1;
        self.0 = old >> 1 | bit << 15;
        usize::from(self.0 >> (16 - bits))
    }
}

/// Noise for a plane.
struct Patch {
    values: Vec<i32>,
    size: (usize, usize),
}

/// What samples can be, and how grain is put on them.
struct Look<'a> {
    grain: &'a FilmGrain,
    /// Bits of a sample above 8.
    more: u32,
    shifts: (u8, u8),
    /// The least and the most, of luma, then chroma.
    range: [(i32, i32); 2],
}

/// Puts the grain the header tells on the planes.
pub(super) fn add<S: Sample>(
    sequence: &Sequence,
    header: &FrameHeader,
    planes: &mut [Plane<S>],
) -> Result<(), Error> {
    /// The matrix of pictures that are not YUV.
    const NO_MATRIX: u8 = 0;
    let Some(grain) = &header.grain else {
        return Ok(());
    };
    let more = u32::from(sequence.depth) - 8;
    let most = (1 << sequence.depth) - 1;
    let size = |plane| {
        let size = (header.size.width, header.size.height);
        sequence.layout.plane_size(plane, size)
    };
    let range = if grain.clip {
        let chroma = if sequence.color.matrix == NO_MATRIX {
            235
        } else {
            240
        };
        [(16 << more, 235 << more), (16 << more, chroma << more)]
    } else {
        [(0, most); 2]
    };
    let look = Look {
        grain,
        more,
        shifts: sequence.layout.shifts(),
        range,
    };
    let luma_noise = look.luma_noise()?;
    let mut patches = Vec::new();
    for chroma in &grain.chroma[..planes.len() - 1] {
        patches.push(look.chroma_noise(chroma, patches.len(), &luma_noise)?);
    }
    // chroma first, it follows the luma there was
    let [luma, chroma @ ..] = planes else {
        return Ok(());
    };
    for (at, plane) in chroma.iter_mut().enumerate() {
        let own = &grain.chroma[at];
        if !look.has(own) {
            continue;
        }
        let image = look.image(&patches[at], size(at + 1), look.shifts)?;
        look.add_chroma(own, (plane, &image), luma, (size(0).0, size(1)));
    }
    if !grain.luma_points.is_empty() {
        let image = look.image(&luma_noise, size(0), (0, 0))?;
        let table = table(&grain.luma_points);
        let (width, height) = size(0);
        for row in 0..height {
            let samples = luma.row_mut(0, row, width);
            for (sample, &noise) in samples.iter_mut().zip(image.row(row)) {
                let strength = look.strength(&table, sample.value());
                *sample = S::of(look.mix(sample.value(), strength, noise, 0));
            }
        }
    }
    Ok(())
}

impl Patch {
    fn row(&self, row: usize) -> &[i32] {
        &self.values[row * self.size.0..][..self.size.0]
    }

    /// Adds to each value those before it, times their `coefficients`, and what `extra` gives.
    fn follow(
        &mut self,
        look: &Look<'_>,
        coefficients: &[i32],
        extra: impl Fn(usize, usize) -> i32,
    ) {
        let (width, height) = self.size;
        let lag = look.grain.lag;
        let shift = look.grain.coefficient_shift;
        for y in 3..height {
            for x in 3..width - 3 {
                let at = y * width + x;
                let mut sum = extra(x, y);
                let mut taps = coefficients;
                for up in (0..=lag).rev() {
                    let count = if up == 0 { lag } else { 2 * lag + 1 };
                    let (row, rest) = taps.split_at(count);
                    taps = rest;
                    let near = &self.values[at - up * width - lag..][..count];
                    sum += near
                        .iter()
                        .zip(row)
                        .map(|(near, tap)| near * tap)
                        .sum::<i32>();
                }
                let value = self.values[at] + ((sum + (1 << (shift - 1))) >> shift);
                self.values[at] = look.clip(value);
            }
        }
    }
}

impl Look<'_> {
    fn has(&self, chroma: &ChromaGrain) -> bool {
        self.grain.chroma_from_luma || !chroma.points.is_empty()
    }

    /// Keeps noise in the range of samples around their middle.
    fn clip(&self, value: i32) -> i32 {
        let half = 128 << self.more;
        value.clamp(-half, half - 1)
    }

    fn white(&self, seed: u16, size: (usize, usize)) -> Result<Patch, Error> {
        let mut random = Random(seed);
        let shift = 4 - self.more + self.grain.scale_shift;
        let half = (1 << shift) >> 1;
        let mut values = filled(size.0 * size.1, 0)?;
        for value in &mut values {
            *value = (i32::from(NOISE[random.next(11)]) + half) >> shift;
        }
        Ok(Patch { values, size })
    }

    fn luma_noise(&self) -> Result<Patch, Error> {
        if self.grain.luma_points.is_empty() {
            return Ok(Patch {
                values: Vec::new(),
                size: PATCH,
            });
        }
        let mut patch = self.white(self.grain.seed, PATCH)?;
        patch.follow(self, &self.grain.luma_coefficients, |_, _| 0);
        Ok(patch)
    }

    /// The noise of Cb or Cr, which can follow that of luma.
    fn chroma_noise(&self, chroma: &ChromaGrain, at: usize, luma: &Patch) -> Result<Patch, Error> {
        const SEEDS: [u16; 2] = [0xB524, 0x49D8];
        let (across, down) = self.shifts;
        let size = (
            if across > 0 { 44 } else { PATCH.0 },
            if down > 0 { 38 } else { PATCH.1 },
        );
        if !self.has(chroma) {
            return Ok(Patch {
                values: Vec::new(),
                size,
            });
        }
        let mut patch = self.white(self.grain.seed ^ SEEDS[at], size)?;
        let lag = self.grain.lag;
        let (own, of_luma) = chroma.coefficients.split_at(2 * lag * (lag + 1));
        let shift = across + down;
        patch.follow(self, own, |x, y| {
            let Some(factor) = of_luma.first() else {
                return 0;
            };
            let left = ((x - 3) << across) + 3;
            let top = ((y - 3) << down) + 3;
            let rows = top..=top + usize::from(down);
            let sum: i32 = rows
                .map(|row| {
                    luma.row(row)[left..=left + usize::from(across)]
                        .iter()
                        .sum::<i32>()
                })
                .sum();
            factor * ((sum + ((1 << shift) >> 1)) >> shift)
        });
        Ok(patch)
    }

    /// Covers a plane with pieces of `patch`.
    fn image(
        &self,
        patch: &Patch,
        (width, height): (usize, usize),
        (across, down): (u8, u8),
    ) -> Result<Patch, Error> {
        let (piece_width, piece_height) = (PIECE >> across, PIECE >> down);
        let (over_width, over_height) = (OVER >> across, OVER >> down);
        let line = width + piece_width + over_width;
        let mut image = Patch {
            values: filled(line * height, 0)?,
            size: (line, height),
        };
        // the rows a stripe leaves for the next
        let mut rest = filled(line * over_height, 0)?;
        let mut stripe = filled(line * (piece_height + over_height), 0)?;
        for (number, top) in (0..height).step_by(piece_height).enumerate() {
            let mut random = Random(self.stripe_seed(number));
            for left in (0..width).step_by(piece_width) {
                let place = random.next(8);
                let first = |place: usize, shift: u8| {
                    if shift > 0 { 6 + place } else { 9 + 2 * place }
                };
                let (x, y) = (first(place >> 4, across), first(place & 15, down));
                for (row, out) in stripe.chunks_exact_mut(line).enumerate() {
                    let from = &patch.row(y + row)[x..][..piece_width + over_width];
                    let out = &mut out[left..][..from.len()];
                    let mut from = from.iter();
                    if self.grain.overlap && left > 0 {
                        for (at, out) in out[..over_width].iter_mut().enumerate() {
                            let new = from.next().copied().unwrap_or(0);
                            *out = self.blend(*out, new, at, over_width);
                        }
                    }
                    let skipped = out.len() - from.len();
                    for (out, &new) in out[skipped..].iter_mut().zip(from) {
                        *out = new;
                    }
                }
            }
            let (now, after) = stripe.split_at(line * piece_height);
            for (row, from) in now.chunks_exact(line).enumerate().take(height - top) {
                let out = &mut image.values[(top + row) * line..][..line];
                out.copy_from_slice(from);
                if self.grain.overlap && number > 0 && row < over_height {
                    for (out, &old) in out.iter_mut().zip(&rest[row * line..]) {
                        *out = self.blend(old, *out, row, over_height);
                    }
                }
            }
            rest.copy_from_slice(after);
        }
        Ok(image)
    }

    fn stripe_seed(&self, number: usize) -> u16 {
        let high = (number * 37 + 178) & 255;
        let low = (number * 173 + 105) & 255;
        self.grain.seed ^ (high << 8 | low) as u16
    }

    /// Goes from the noise of one piece to that of the next, `at` of the samples both have.
    fn blend(&self, old: i32, new: i32, at: usize, over: usize) -> i32 {
        let (first, second) = match (over, at) {
            (1, _) => (23, 22),
            (_, 0) => (27, 17),
            _ => (17, 27),
        };
        self.clip((old * first + new * second + 16) >> 5)
    }

    fn add_chroma<S: Sample>(
        &self,
        chroma: &ChromaGrain,
        (plane, image): (&mut Plane<S>, &Patch),
        luma: &Plane<S>,
        (luma_width, (width, height)): (usize, (usize, usize)),
    ) {
        let grain = self.grain;
        let table = table(if grain.chroma_from_luma {
            &grain.luma_points
        } else {
            &chroma.points
        });
        let (across, down) = self.shifts;
        for row in 0..height {
            let luma = luma.row(0, row << down, luma_width);
            let samples = plane.row_mut(0, row, width);
            for (x, (sample, &noise)) in samples.iter_mut().zip(image.row(row)).enumerate() {
                let left = x << across;
                let mut near = luma[left].value();
                if across > 0 {
                    let right = luma[(left + 1).min(luma_width - 1)];
                    near = (near + right.value() + 1) >> 1;
                }
                if !grain.chroma_from_luma {
                    let sum = near * chroma.luma_factor + sample.value() * chroma.factor;
                    let sum = (sum >> 6) + (chroma.offset << self.more);
                    near = sum.clamp(0, (256 << self.more) - 1);
                }
                let strength = self.strength(&table, near);
                *sample = S::of(self.mix(sample.value(), strength, noise, 1));
            }
        }
    }

    /// How strong the grain is on a sample.
    fn strength(&self, table: &[i32; 257], sample: i32) -> i32 {
        let at = (sample >> self.more) as usize;
        let part = sample & ((1 << self.more) - 1);
        let half = (1 << self.more) >> 1;
        table[at] + (((table[at + 1] - table[at]) * part + half) >> self.more)
    }

    fn mix(&self, sample: i32, strength: i32, noise: i32, kind: usize) -> i32 {
        let shift = self.grain.scaling;
        let noise = (strength * noise + (1 << (shift - 1))) >> shift;
        let (least, most) = self.range[kind];
        (sample + noise).clamp(least, most)
    }
}

/// The strength for each brightness, on the lines between the points, the last one twice.
fn table(points: &[GrainPoint]) -> [i32; 257] {
    let mut table = [0; 257];
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return table;
    };
    table[..usize::from(first.value)].fill(first.scaling.into());
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let len = i32::from(to.value) - i32::from(from.value);
        let rise = i32::from(to.scaling) - i32::from(from.scaling);
        let step = rise * ((65536 + (len >> 1)) / len);
        let out = &mut table[usize::from(from.value)..usize::from(to.value)];
        for (x, out) in (0..).zip(out) {
            *out = i32::from(from.scaling) + ((x * step + 32768) >> 16);
        }
    }
    table[last.value.into()..].fill(last.scaling.into());
    table
}
