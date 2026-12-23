//! Shapes the noise of coding in time: filters that run over the spectrum.

use aurea_math::sin;
use core::f32::consts::FRAC_PI_2;

use super::bands::Bands;
use super::channel::{FRAME, Layout, SHORT};
use crate::Error;
use crate::bits::Bits;

/// The most factors of a filter over a long block, and over a short one.
const LONGEST: [usize; 2] = [12, 7];

#[derive(Clone, Copy, Debug)]
struct Filter {
    /// Where in the spectrum it runs.
    from: usize,
    to: usize,
    /// Whether it runs from the end to the start.
    downward: bool,
    factors: [f32; LONGEST[0]],
    /// How many factors it has.
    order: usize,
}

/// The filters of a channel.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shaping {
    /// Three over a long block, or one over each short one.
    filters: [Filter; 8],
}

impl Shaping {
    pub(super) const fn new() -> Self {
        const NONE: Filter = Filter {
            from: 0,
            to: 0,
            downward: false,
            factors: [0.0; LONGEST[0]],
            order: 0,
        };
        Self { filters: [NONE; 8] }
    }

    pub(super) fn apply(&self, spectrum: &mut [f32; FRAME]) {
        for filter in &self.filters {
            let factors = &filter.factors[..filter.order];
            let part = &mut spectrum[filter.from..filter.to];
            if factors.is_empty() {
                continue;
            }
            if filter.downward {
                run(factors, part.iter_mut().rev());
            } else {
                run(factors, part.iter_mut());
            }
        }
    }
}

/// Takes from each value the ones given before it times the factors.
fn run<'a>(factors: &[f32], values: impl Iterator<Item = &'a mut f32>) {
    // the ones before, the last first
    let mut before = [0.0; LONGEST[0]];
    for value in values {
        let taken: f32 = factors.iter().zip(&before).map(|(f, b)| f * b).sum();
        *value -= taken;
        before.copy_within(..LONGEST[0] - 1, 1);
        before[0] = *value;
    }
}

pub(super) fn read_shaping(
    bits: &mut Bits<'_>,
    layout: &Layout,
    bands: &Bands,
) -> Result<Shaping, Error> {
    let short = layout.is_short();
    let kind = usize::from(short);
    let [count_bits, len_bits, order_bits] = [[2, 6, 5], [1, 4, 3]][kind];
    let starts = layout.starts(bands);
    let last = bands.shaped[kind].min(layout.bands);
    let mut out = Shaping::new();
    let mut filters = out.filters.iter_mut();
    for block in 0..if short { 8 } else { 1 } {
        let count = bits.take(count_bits);
        let fine = count > 0 && bits.flag();
        let mut top = starts.len() - 1;
        for _ in 0..count {
            let bottom = top.saturating_sub(bits.index(len_bits));
            let order = bits.index(order_bits);
            if order > LONGEST[kind] {
                return Err(Error::Damaged);
            }
            let start = |band: usize| block * SHORT + usize::from(starts[band.min(last)]);
            let (from, to) = (start(bottom), start(top));
            top = bottom;
            if order == 0 {
                continue;
            }
            let downward = bits.flag();
            let factors = read_filter(bits, order, fine);
            if let Some(filter) = filters.next() {
                *filter = Filter {
                    from,
                    to,
                    downward,
                    factors,
                    order,
                };
            }
        }
    }
    Ok(out)
}

/// Reads the reflections of a filter, and gives the factors that do the same.
fn read_filter(bits: &mut Bits<'_>, order: usize, fine: bool) -> [f32; LONGEST[0]] {
    let full = if fine { 4 } else { 3 };
    // the top bit may be left out
    let sent = full - u32::from(bits.flag());
    let mut factors = [0.0; LONGEST[0]];
    for at in 0..order {
        let value = i16::from((bits.byte(sent) << (8 - sent)).cast_signed() >> (8 - sent));
        // the steps of the two signs differ by one
        let steps = f32::from(1_u8 << (full - 1)) + if value < 0 { 0.5 } else { -0.5 };
        let reflection = sin(f32::from(value) * FRAC_PI_2 / steps);
        let before = factors;
        for (factor, mirrored) in factors[..at].iter_mut().zip(before[..at].iter().rev()) {
            *factor += reflection * mirrored;
        }
        factors[at] = reflection;
    }
    factors
}
