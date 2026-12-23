//! The curve of the loudest frequencies, kept as lines between 0 and 32768, and the filter that
//! brings it back. Both sides must get the same filter, so all is in integers.

use core::array::from_fn;

use super::tables::{
    COSINES, FURTHER, NARROW_CURVES, NARROW_FOLLOWS, NARROW_GAPS, NARROW_KINDS, NARROW_ORDER,
    NARROW_SECOND, OFF, ROUGH, WIDE_CURVES, WIDE_FOLLOWS, WIDE_GAPS, WIDE_KINDS, WIDE_ORDER,
    WIDE_SECOND,
};
use crate::opus::range::{Range, bits_of};

/// The most lines.
pub(super) const LINES: usize = 16;

/// The lines, of which narrow sound has only the first ten.
#[derive(Clone, Copy)]
pub(super) struct Curve {
    lines: [i32; LINES],
    count: usize,
}

/// What the last samples add to the next, the nearest first.
pub(super) type Filter = [f32; LINES];

/// The numbers for sound of one width.
struct Width {
    curves: fn(usize) -> &'static [u8],
    kinds: &'static [&'static [u8]; 32],
    first_kind: u8,
    follows: [&'static [i32]; 2],
    second: &'static [u16; 32],
    gaps: &'static [i32],
    order: &'static [usize],
    /// The size of a step, in 65536ths.
    step: i32,
}

const NARROW: Width = Width {
    curves: |at| &NARROW_CURVES[at],
    kinds: &NARROW_KINDS,
    first_kind: b'a',
    follows: [&NARROW_FOLLOWS[0], &NARROW_FOLLOWS[1]],
    second: &NARROW_SECOND,
    gaps: &NARROW_GAPS,
    order: &NARROW_ORDER,
    step: 11796,
};

const WIDE: Width = Width {
    curves: |at| &WIDE_CURVES[at],
    kinds: &WIDE_KINDS,
    first_kind: b'i',
    follows: [&WIDE_FOLLOWS[0], &WIDE_FOLLOWS[1]],
    second: &WIDE_SECOND,
    gaps: &WIDE_GAPS,
    order: &WIDE_ORDER,
    step: 9830,
};

fn width(is_wide: bool) -> &'static Width {
    if is_wide { &WIDE } else { &NARROW }
}

/// How much a step on a line moves it, the less the closer its neighbours are.
fn weight(below: i32, line: i32, above: i32) -> i32 {
    let square = ((1024 / (line - below) + 1024 / (above - line)) << 16).unsigned_abs();
    let bits = bits_of(square);
    let part = (square >> (bits - 8) & 127).cast_signed();
    let whole = if bits % 2 == 1 { 32768 } else { 46214 } >> ((32 - bits) / 2);
    whole + ((213 * part * whole) >> 16)
}

impl Curve {
    pub(super) fn read(range: &mut Range<'_>, is_wide: bool, is_voiced: bool) -> Self {
        let width = width(is_wide);
        let rough = range.symbol(&ROUGH[usize::from(is_wide) * 2 + usize::from(is_voiced)]);
        let base = (width.curves)(rough);
        let count = base.len();
        let mut steps = [0; LINES];
        for (step, kind) in steps.iter_mut().zip(width.kinds[rough]) {
            let kind = usize::from(kind - width.first_kind);
            let symbol = range.symbol(&OFF[usize::from(is_wide)][kind]);
            let mut far = i32::try_from(symbol).unwrap_or(0) - 4;
            if far.abs() == 4 {
                far += far.signum() * i32::try_from(range.symbol(&FURTHER)).unwrap_or(0);
            }
            *step = far;
        }
        let mut lines = [0; LINES];
        let mut off = 0;
        for at in (0..count).rev() {
            if at + 1 < count {
                let second = usize::from(width.second[rough] >> at & 1);
                off = (off * width.follows[second][at]) >> 8;
            } else {
                off = 0;
            }
            off += (((steps[at] << 10) - steps[at].signum() * 102) * width.step) >> 16;
            let line = |at: usize| base.get(at).map_or(256, |line| i32::from(*line));
            let below = at.checked_sub(1).map_or(0, line);
            let weight = weight(below, line(at), line(at + 1));
            lines[at] = ((line(at) << 7) + (off << 14) / weight).clamp(0, 32767);
        }
        let mut curve = Self { lines, count };
        curve.settle(width.gaps);
        curve
    }

    /// Moves lines apart that are closer than `gaps`.
    fn settle(&mut self, gaps: &[i32]) {
        let lines = &mut self.lines[..self.count];
        let count = lines.len();
        for _ in 0..20 {
            let room = |at: usize| {
                let below = at.checked_sub(1).map_or(0, |at| lines[at]);
                lines.get(at).copied().unwrap_or(32768) - below - gaps[at]
            };
            let tightest = (0..=count).min_by_key(|at| room(*at)).unwrap_or(0);
            if room(tightest) >= 0 {
                return;
            }
            if tightest == 0 {
                lines[0] = gaps[0];
            } else if tightest == count {
                lines[count - 1] = 32768 - gaps[count];
            } else {
                let half = gaps[tightest] >> 1;
                let low = half + gaps[..tightest].iter().sum::<i32>();
                let high = 32768 - half - gaps[tightest + 1..].iter().sum::<i32>();
                let middle = (lines[tightest - 1] + lines[tightest] + 1) >> 1;
                // `low` can be over `high` only for gaps that no curve has
                let middle = middle.min(high).max(low);
                lines[tightest - 1] = middle - half;
                lines[tightest] = middle - half + gaps[tightest];
            }
        }
        lines.sort_unstable();
        let mut below = 0;
        for (line, gap) in lines.iter_mut().zip(gaps) {
            *line = (*line).max((below + gap).min(32767));
            below = *line;
        }
        let mut above = 32768;
        for (line, gap) in lines.iter_mut().zip(&gaps[1..]).rev() {
            *line = (*line).min(above - gap);
            above = *line;
        }
    }

    /// The curve `quarters` of the way from `before` to this.
    pub(super) fn between(&self, before: &Self, quarters: i32) -> Self {
        Self {
            lines: from_fn(|at| {
                let from = before.lines[at];
                from + ((quarters * (self.lines[at] - from)) >> 2)
            }),
            count: self.count,
        }
    }

    pub(super) fn filter(&self) -> Filter {
        let order = width(self.count == LINES).order;
        let mut cosines = [0_i64; LINES];
        for (line, place) in self.lines.iter().zip(order) {
            let (at, part) = ((line >> 8).unsigned_abs() as usize, line & 255);
            let step = COSINES[at + 1] - COSINES[at];
            cosines[*place] = i64::from((COSINES[at] * 256 + step * part + 4) >> 3);
        }
        let half = self.count / 2;
        let (even, odd) = (product(&cosines, half), product(&cosines[1..], half));
        let mut filter = [0; LINES];
        for at in 0..half {
            let (sum, difference) = (even[at + 1] + even[at], odd[at + 1] - odd[at]);
            filter[at] = -difference - sum;
            filter[self.count - 1 - at] = difference - sum;
        }
        limit(&mut filter[..self.count]);
        #[allow(clippy::cast_precision_loss)]
        let filter = filter.map(|x| ((x + 16) >> 5) as f32 / 4096.0);
        filter
    }
}

/// Multiplies `count` pairs of roots, given by every second of `cosines`. The result is the same
/// from both ends, and only one half is given.
fn product(cosines: &[i64], count: usize) -> [i64; LINES / 2 + 1] {
    let mut product = [0; LINES / 2 + 1];
    product[0] = 1 << 16;
    product[1] = -cosines[0];
    for k in 1..count {
        let cosine = cosines[2 * k];
        let before = product;
        for at in 1..=k + 1 {
            // the one past the middle is the one before it
            let this = if at == k + 1 {
                before[k - 1]
            } else {
                before[at]
            };
            let two = at.checked_sub(2).map_or(0, |at| before[at]);
            product[at] = this + two - ((cosine * before[at - 1] + 32768) >> 16);
        }
    }
    product
}

/// Draws the filter in, the later parts more.
fn narrow(filter: &mut [i64], factor: i64) {
    let mut now = factor;
    for x in filter {
        *x = (*x * now) >> 16;
        now = (factor * now + 32768) >> 16;
    }
}

/// Draws the filter in until it fits, and does not swing up.
fn limit(filter: &mut [i64]) {
    let mut fits = false;
    for _ in 0..10 {
        let mut most = 0;
        let mut place = 0;
        for (at, x) in filter.iter().enumerate() {
            if x.abs() > most {
                (most, place) = (x.abs(), at);
            }
        }
        let most = ((most + 16) >> 5).min(163_838);
        if most <= 32767 {
            fits = true;
            break;
        }
        let place = i64::try_from(place).unwrap_or(0);
        let factor = 65470 - ((most - 32767) << 14) / ((most * (place + 1)) >> 2);
        narrow(filter, factor);
    }
    if !fits {
        for x in &mut *filter {
            *x = ((*x + 16) >> 5).clamp(-32768, 32767) << 5;
        }
    }
    for round in 0..16 {
        if is_stable(filter) {
            return;
        }
        narrow(filter, 65536 - (2 << round));
    }
}

fn is_stable(filter: &[i64]) -> bool {
    let mut row = [0; LINES];
    for (row, x) in row.iter_mut().zip(filter) {
        *row = (x + 16) >> 5 << 12;
    }
    if row.iter().sum::<i64>() > 4096 << 12 {
        return false;
    }
    let mut gain = 1_i64 << 30;
    for k in (0..filter.len()).rev() {
        if row[k].abs() > 16_773_022 {
            return false;
        }
        let turned = -row[k] << 7;
        let rest = (1 << 30) - ((turned * turned) >> 32);
        gain = ((gain * rest) >> 32) << 2;
        if gain < 107_374 {
            return false;
        }
        // one over `rest`, with `bits` after the point
        let bits = i64::BITS - rest.leading_zeros();
        let rough = ((1 << 29) - 1) / (rest >> (bits - 15));
        let error = (1 << 29) - (((rest << (31 - bits)) * rough) >> 16);
        let inverse = (rough << 16) + ((error * rough) >> 13);
        let before = row;
        for n in 0..k {
            let part = (before[k - n - 1] * turned + (1 << 30)) >> 31;
            let x = (before[n] - part).clamp(i32::MIN.into(), i32::MAX.into());
            let x = (x * inverse + (1 << (bits - 1))) >> bits;
            if i32::try_from(x).is_err() {
                return false;
            }
            row[n] = x;
        }
    }
    true
}
