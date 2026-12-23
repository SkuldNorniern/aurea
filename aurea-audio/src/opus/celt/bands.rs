//! The shapes of all bands. One without bits gets its shape from a lower band, or noise.

use core::f32::consts::SQRT_2;
use core::iter::zip;
use core::ops::Range as Span;

use aurea_math::{exp2, sqrt};

use super::Frame;
use super::allocation::{Allocation, BIT, int};
use super::band::{Part, Reader, WIDEST, keep, next};
use super::energy::Loudness;
use super::shape::scale_to;
use super::tables::{BANDS, EDGES};
use crate::opus::range::Range;

/// All amplitudes of the bands of the longest frame.
pub(super) const LONGEST: usize = 800;

/// The shapes of all bands, a channel each.
pub(super) type Kept = [[f32; LONGEST]; 2];

/// In which blocks of each band there is sound, for both channels.
pub(super) type Sounding = [[u32; 2]; BANDS];

/// Where a band takes its shape from.
struct Source {
    /// The first amplitude.
    at: usize,
    /// The bands it comes from.
    bands: Span<usize>,
}

impl Source {
    /// The amplitudes below `below` for `band`.
    fn new(frame: &Frame, below: usize, band: usize) -> Self {
        let edge = |band: usize| EDGES[band] << frame.size;
        let len = frame.width(band);
        let at = edge(below).saturating_sub(len).max(edge(frame.start));
        let first = (frame.start..below).rev().find(|band| edge(*band) <= at);
        let end = (below..band).find(|band| edge(*band) >= at + len);
        Self {
            at,
            bands: first.unwrap_or(frame.start)..end.unwrap_or(band),
        }
    }
}

/// What the frame says about its shapes.
pub(super) struct Shaping {
    /// How far few pulses are spread out.
    pub(super) spread: usize,
    /// The change of the blocks of each band.
    pub(super) changes: [i32; BANDS],
}

/// The shapes read so far, for higher bands to take over.
struct Taken<'a> {
    kept: &'a mut Kept,
    sounding: Sounding,
    /// Bands are taken from below this one, if there is one.
    below: Option<usize>,
}

impl Taken<'_> {
    /// Makes `band` the one to take from below of, when there is enough there.
    fn raise(&mut self, frame: &Frame, band: usize, is_rich: bool) {
        let (start, span) = (frame.span(frame.start).start, frame.span(band));
        let is_second = band == frame.start + 1;
        let is_enough = span.start >= start + span.len() || is_second;
        if is_enough && (is_rich || self.below.is_none()) {
            self.below = Some(band);
        }
        if is_second {
            // the second band can be wider than the first
            let more = span.len().saturating_sub(span.start - start);
            for kept in &mut *self.kept {
                kept.copy_within(span.start - more..span.start, span.start);
            }
        }
    }

    /// Joins the shapes of both channels below `band`.
    fn join(&mut self, frame: &Frame, band: usize) {
        let span = frame.span(frame.start).start..frame.span(band).start;
        let [one, two] = &mut *self.kept;
        for (a, b) in zip(&mut one[span.clone()], &two[span]) {
            *a = (*a + b) / 2.0;
        }
    }

    /// The blocks with sound in the bands of `source`, for each channel.
    fn filled(&self, source: &Source) -> [u32; 2] {
        let bands = &self.sounding[source.bands.clone()];
        let both = |[a, b]: [u32; 2], [x, y]: &[u32; 2]| [a | x, b | y];
        bands.iter().fold([0; 2], both)
    }
}

/// The bits of a frame as its bands use them up.
struct Bits<'a> {
    allocation: &'a Allocation,
    total: i32,
    balance: i32,
}

impl Bits<'_> {
    /// The bits of `band`, when `used` are used. Gives them with those left for the frame.
    fn take(&mut self, band: usize, used: i32) -> (i32, i32) {
        let left = self.total - used - 1;
        let allocation = self.allocation;
        if band >= allocation.coded {
            return (0, left);
        }
        let share = self.balance / int(allocation.coded - band).min(3);
        let most = (left + 1).min(16383);
        let bits = (allocation.shape[band] + share).min(most).max(0);
        (bits, left)
    }
}

/// Reads all shapes into `shapes`, a channel each. Gives where there is sound.
pub(super) fn read(
    range: &mut Range<'_>,
    frame: &Frame,
    (shaping, allocation): (&Shaping, &Allocation),
    seed: &mut u32,
    shapes: &mut Kept,
    kept: &mut Kept,
) -> Sounding {
    let blocks = frame.blocks();
    let mut bits = Bits {
        allocation,
        total: range.size() * BIT - if allocation.has_repair { BIT } else { 0 },
        balance: allocation.balance,
    };
    let mut reader = Reader {
        range,
        left: 0,
        seed: *seed,
        spread: shaping.spread,
    };
    let mut taken = Taken {
        kept,
        sounding: [[0; 2]; BANDS],
        below: None,
    };
    let mut is_rich = true;
    for band in frame.start..frame.end {
        let used = reader.range.used_eighths();
        if band > frame.start {
            bits.balance -= used;
        }
        taken.raise(frame, band, is_rich);
        if allocation.apart && band == allocation.joined {
            taken.join(frame, band);
        }
        let change = shaping.changes[band];
        let is_noise = shaping.spread == 3 && blocks == 1 && change >= 0;
        let source = taken.below.filter(|_| !is_noise);
        let source = source.map(|below| Source::new(frame, below, band));
        let all = [(1 << blocks) - 1; 2];
        let filled = source.as_ref().map_or(all, |source| taken.filled(source));
        let mut part = Part {
            band,
            size: int(frame.size),
            bits: 0,
            blocks,
            filled: 0,
            gain: 1.0,
        };
        (part.bits, reader.left) = bits.take(band, used);
        is_rich = part.bits > int(frame.width(band)) * BIT;
        let at = source.map(|source| source.at);
        let is_joined = band >= allocation.joined;
        taken.sounding[band] = if frame.channels == 2 && !(allocation.apart && !is_joined) {
            part.filled = filled[0] | filled[1];
            read_both(
                &mut reader,
                part,
                (change, is_joined),
                frame,
                shapes,
                (taken.kept, at),
            )
        } else {
            read_each(
                &mut reader,
                part,
                (change, filled),
                frame,
                shapes,
                (taken.kept, at),
            )
        };
        bits.balance += allocation.shape[band] + used;
    }
    *seed = reader.seed;
    taken.sounding
}

/// Copies `len` kept amplitudes out, as those that are read next go to the same place.
fn copy(kept: &[f32], at: Option<usize>, len: usize) -> Option<[f32; WIDEST]> {
    at.map(|at| {
        let mut copy = [0.0; WIDEST];
        copy[..len].copy_from_slice(&kept[at..][..len]);
        copy
    })
}

/// Reads a band of one channel, or of both apart.
fn read_each(
    reader: &mut Reader<'_, '_>,
    part: Part,
    (change, filled): (i32, [u32; 2]),
    frame: &Frame,
    shapes: &mut Kept,
    (kept, at): (&mut Kept, Option<usize>),
) -> [u32; 2] {
    let span = frame.span(part.band);
    let mut sounding = [0; 2];
    for channel in 0..frame.channels {
        let part = Part {
            bits: part.bits / int(frame.channels),
            filled: filled[channel],
            ..part
        };
        let source = copy(&kept[channel], at, span.len());
        let source = source.as_ref().map(|source| &source[..span.len()]);
        let shape = &mut shapes[channel][span.clone()];
        sounding[channel] = reader.one(part, change, shape, source);
        keep(&mut kept[channel][span.clone()], shape);
    }
    if frame.channels == 1 {
        sounding[1] = sounding[0];
    }
    sounding
}

/// Reads a band of both channels at once.
fn read_both(
    reader: &mut Reader<'_, '_>,
    part: Part,
    how: (i32, bool),
    frame: &Frame,
    [left, right]: &mut Kept,
    (kept, at): (&mut Kept, Option<usize>),
) -> [u32; 2] {
    let span = frame.span(part.band);
    let source = copy(&kept[0], at, span.len());
    let source = source.as_ref().map(|source| &source[..span.len()]);
    let shapes = [&mut left[span.clone()], &mut right[span.clone()]];
    [reader.both(part, how, shapes, source, &mut kept[0][span]); 2]
}

/// Puts noise into the short blocks that got no sound at all, as loud as the quieter of the two
/// frames before.
pub(super) fn repair(
    frame: &Frame,
    allocation: &Allocation,
    sounding: &Sounding,
    [now, before, earlier]: [&Loudness; 3],
    seed: &mut u32,
    shapes: &mut Kept,
) {
    for band in frame.start..frame.end {
        let len = frame.width(band);
        let depth = (1 + allocation.shape[band]) / int(len);
        #[allow(clippy::cast_precision_loss)]
        let (most, scale) = (0.5 * exp2(-0.125 * depth as f32), 1.0 / sqrt(len as f32));
        for (channel, shape) in shapes.iter_mut().take(frame.channels).enumerate() {
            let quiet = |loudness: &Loudness| {
                if frame.channels == 1 {
                    loudness[0][band].max(loudness[1][band])
                } else {
                    loudness[channel][band]
                }
            };
            let fall = (now[channel][band] - quiet(before).min(quiet(earlier))).max(0.0);
            let more = if frame.size == 3 { SQRT_2 } else { 1.0 };
            let noise = (2.0 * more * exp2(-fall)).min(most) * scale;
            let shape = &mut shape[frame.span(band)];
            let mut is_changed = false;
            for block in 0..1 << frame.size {
                if sounding[band][channel] >> block & 1 != 0 {
                    continue;
                }
                is_changed = true;
                for x in shape[block..].iter_mut().step_by(1 << frame.size) {
                    *x = if next(seed) & 0x8000 != 0 {
                        noise
                    } else {
                        -noise
                    };
                }
            }
            if is_changed {
                scale_to(shape, 1.0);
            }
        }
    }
}
