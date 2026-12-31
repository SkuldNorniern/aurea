//! Predicts blocks from the samples beside them (8.4.4.2 of the specification).

use super::super::queue::Intra;
use super::super::wave::Read;
use super::{Canvas, Rows};
use crate::common::sample::Sample;

/// The most samples beside a block: twice its side at the left and above, and the corner.
const MOST: usize = 4 * 32 + 1;

/// The samples beside a block, from the lowest one at the left up to the corner, and on to the last
/// one above.
struct Beside<S> {
    samples: [S; MOST],
    count: usize,
    /// Whether any of them was there.
    has_any: bool,
}

impl<S: Sample> Beside<S> {
    /// Adds samples that are there.
    #[inline(always)]
    fn add(&mut self, samples: impl Iterator<Item = S>) {
        let first = self.count;
        for (out, sample) in self.samples[first..].iter_mut().zip(samples) {
            *out = sample;
            self.count += 1;
        }
        if !self.has_any && self.count > first {
            self.has_any = true;
            let sample = self.samples[first];
            self.samples[..first].fill(sample);
        }
    }

    /// Takes the last one for others that are not there.
    #[inline(always)]
    fn skip(&mut self, count: usize) {
        if self.has_any {
            let last = self.samples[self.count - 1];
            self.samples[self.count..][..count].fill(last);
        }
        self.count += count;
    }
}

pub(super) fn predict<S: Sample>(read: &Read<'_>, out: &mut Canvas<'_, S>, block: &Intra) {
    let sequence = read.sequence;
    let plane = usize::from(block.plane);
    let rows = &mut out.planes[plane];
    let side = 1_usize << block.size;
    let depth = sequence.depth(plane);
    let is_alone = read.slices[0].settings.intra_alone;
    let mut line = Beside {
        samples: [S::default(); MOST],
        count: 0,
        has_any: false,
    };
    if is_alone {
        gather_intra(read, (rows, &out.above[plane]), block, &mut line);
    } else {
        gather((rows, &out.above[plane]), block, &mut line);
    }
    if !line.has_any {
        line.samples.fill(S::of(1 << (depth - 1)));
    }
    let is_luma = plane == 0;
    let filters = !sequence.extras.plain_edges && (is_luma || sequence.shifts(1) == (0, 0));
    if filters && is_smoothed(block) {
        let is_strong = sequence.strong && is_luma && side == 32;
        smooth(&mut line.samples, side, is_strong.then_some(depth));
    }
    let line = &line.samples;
    let (x, y) = (block.x.into(), block.y.into());
    let has_edges = is_luma && side < 32;
    match block.mode {
        0 => planar(rows, (x, y), line, side),
        1 => mean(rows, (x, y), line, (side, has_edges)),
        mode => {
            let has_edges = has_edges && !block.is_plain;
            angle(rows, (x, y), line, (side, mode, has_edges), depth);
        }
    }
}

/// Reads the sample at the left of a row, or above the block.
#[inline(always)]
fn left<S: Sample>(rows: &Rows<'_, S>, x: usize, y: usize) -> S {
    rows.samples[rows.at(x - 1, y)]
}

/// The row of samples above one.
#[inline(always)]
fn top<'a, S>(rows: &'a Rows<'_, S>, above: &'a [S], y: usize) -> &'a [S] {
    if y == rows.first {
        above
    } else {
        &rows.samples[rows.at(0, y - 1)..][..rows.stride]
    }
}

#[inline(always)]
fn gather<S: Sample>((rows, above): (&Rows<'_, S>, &[S]), block: &Intra, line: &mut Beside<S>) {
    let side = 1 << block.size;
    let (x, y) = (usize::from(block.x), usize::from(block.y));
    let sides = block.sides;
    let below = usize::from(sides.below);
    line.skip(side - below);
    if below > 0 {
        let from = y + side;
        line.add((from..from + below).rev().map(|y| left(rows, x, y)));
    }
    if sides.left {
        line.add((y..y + side).rev().map(|y| left(rows, x, y)));
    } else {
        line.skip(side);
    }
    if sides.corner {
        line.add([top(rows, above, y)[x - 1]].into_iter());
    } else {
        line.skip(1);
    }
    let right = usize::from(sides.right);
    let row = top(rows, above, y);
    if sides.top {
        line.add(row[x..][..side + right].iter().copied());
    } else {
        // a slice can start above the next block
        line.skip(side);
        if right > 0 {
            line.add(row[x + side..][..right].iter().copied());
        }
    }
    line.skip(side - right);
}

/// The same where only the samples of intra blocks count.
fn gather_intra<S: Sample>(
    read: &Read<'_>,
    (rows, above): (&Rows<'_, S>, &[S]),
    block: &Intra,
    line: &mut Beside<S>,
) {
    let side = 1 << block.size;
    let (x, y) = (usize::from(block.x), usize::from(block.y));
    let sides = block.sides;
    let (across, down) = read.sequence.shifts(block.plane.into());
    let is_intra = |x: usize, y: usize| read.map.cell((x << across) / 4, (y << down) / 4).is_intra;
    let below = usize::from(sides.below);
    line.skip(side - below);
    let first = y + side;
    let end = first + below;
    for y in (y..end).rev() {
        let is_there = y >= first || sides.left;
        if is_there && is_intra(x - 1, y) {
            line.add([left(rows, x, y)].into_iter());
        } else {
            line.skip(1);
        }
    }
    if sides.corner && is_intra(x - 1, y - 1) {
        line.add([top(rows, above, y)[x - 1]].into_iter());
    } else {
        line.skip(1);
    }
    let end = x + side + usize::from(sides.right);
    for at in x..end {
        let is_there = at >= x + side || sides.top;
        if is_there && is_intra(at, y - 1) {
            line.add([top(rows, above, y)[at]].into_iter());
        } else {
            line.skip(1);
        }
    }
    line.skip(x + 2 * side - end);
}

/// Whether a block is predicted from smoothed samples.
fn is_smoothed(block: &Intra) -> bool {
    let mode = block.mode;
    let near = mode.abs_diff(26).min(mode.abs_diff(10));
    let least = match block.size {
        2 => return false,
        3 => 7,
        4 => 1,
        _ => 0,
    };
    mode != 1 && near > least
}

/// Smooths the samples beside a block. `strong` has the depth if even ones become a line.
fn smooth<S: Sample>(line: &mut [S; MOST], side: usize, strong: Option<u8>) {
    let last = 4 * side;
    let value = |at: usize| line[at].value();
    if let Some(depth) = strong {
        let is_even = |end: usize, middle: usize| {
            (value(2 * side) + value(end) - 2 * value(middle)).abs() < 1 << (depth - 5)
        };
        // the ones at the ends of the block, and the last ones
        if is_even(0, side) && is_even(last, 3 * side) {
            let (first, corner, end) = (value(0), value(2 * side), value(last));
            for at in 1..2 * side {
                let by = at as i32;
                line[at] = S::of(((64 - by) * first + by * corner + 32) >> 6);
                line[2 * side + at] = S::of(((64 - by) * corner + by * end + 32) >> 6);
            }
            return;
        }
    }
    let from = *line;
    let out = line[1..last].iter_mut();
    for (out, near) in out.zip(from.windows(3)) {
        let [a, b, c] = [near[0], near[1], near[2]].map(Sample::value);
        *out = S::of((a + 2 * b + c + 2) >> 2);
    }
}

fn planar<S: Sample>(
    rows: &mut Rows<'_, S>,
    (x, y): (usize, usize),
    line: &[S; MOST],
    side: usize,
) {
    let shift = side.trailing_zeros() + 1;
    let top = &line[2 * side + 1..][..side];
    let right = line[3 * side + 1].value();
    let below = line[side - 1].value();
    for (row, out) in rows.from(x, y).take(side).enumerate() {
        let left = line[2 * side - 1 - row].value();
        let (up, down) = ((side - 1 - row) as i32, row as i32 + 1);
        for (at, (out, top)) in out.iter_mut().zip(top).enumerate() {
            let across = (side - 1 - at) as i32 * left + (at as i32 + 1) * right;
            let sum = across + up * top.value() + down * below + side as i32;
            *out = S::of(sum >> shift);
        }
    }
}

fn mean<S: Sample>(
    rows: &mut Rows<'_, S>,
    (x, y): (usize, usize),
    line: &[S; MOST],
    (side, has_edges): (usize, bool),
) {
    let top = &line[2 * side + 1..][..side];
    let left = &line[side..][..side];
    let sum: i32 = top.iter().chain(left).map(|sample| sample.value()).sum();
    let mean = (sum + side as i32) >> (side.trailing_zeros() + 1);
    for (row, out) in rows.from(x, y).take(side).enumerate() {
        out[..side].fill(S::of(mean));
        if has_edges {
            let left = left[side - 1 - row].value();
            if row == 0 {
                for (out, top) in out.iter_mut().zip(top) {
                    *out = S::of((top.value() + 3 * mean + 2) >> 2);
                }
                out[0] = S::of((left + 2 * mean + top[0].value() + 2) >> 2);
            } else {
                out[0] = S::of((left + 3 * mean + 2) >> 2);
            }
        }
    }
}

/// How far modes from 2 on go across for 32 rows, up to the one straight down.
const ANGLES: [i32; 25] = [
    32, 26, 21, 17, 13, 9, 5, 2, 0, -2, -5, -9, -13, -17, -21, -26, -32, -26, -21, -17, -13, -9,
    -5, -2, 0,
];
/// 256 times 32 by the angles below 0.
const BACK: [i32; 15] = [
    -4096, -1638, -910, -630, -482, -390, -315, -256, -315, -390, -482, -630, -910, -1638, -4096,
];

/// The samples that a mode goes along, `side` places on, with those of the other side before them.
fn along<S: Sample>(line: &[S; MOST], (side, mode, angle): (usize, usize, i32)) -> [S; 3 * 32 + 1] {
    let is_down = mode >= 18;
    let corner = 2 * side;
    let mut from = [S::default(); 3 * 32 + 1];
    if is_down {
        from[side..=3 * side].copy_from_slice(&line[corner..=corner + 2 * side]);
    } else {
        for (out, sample) in from[side..].iter_mut().zip(line[..=corner].iter().rev()) {
            *out = *sample;
        }
    }
    let least = (side as i32 * angle) >> 5;
    if least < -1 {
        for back in 1..=least.unsigned_abs() as usize {
            let at = ((back as i32 * -BACK[mode - 11] + 128) >> 8) as usize;
            from[side - back] = line[if is_down { corner - at } else { corner + at }];
        }
    }
    from
}

/// The rows of a block, or its columns when the mode goes across.
fn slanted<S: Sample>(from: &[S; 3 * 32 + 1], side: usize, angle: i32) -> [S; 32 * 32] {
    let mut block = [S::default(); 32 * 32];
    for (row, out) in block.chunks_mut(side).take(side).enumerate() {
        let far = (row as i32 + 1) * angle;
        let (whole, part) = (far >> 5, far & 31);
        let from = &from[(side as i32 + whole + 1) as usize..];
        if part == 0 {
            out.copy_from_slice(&from[..side]);
            continue;
        }
        for (out, near) in out.iter_mut().zip(from.windows(2)) {
            let sum = (32 - part) * near[0].value() + part * near[1].value() + 16;
            *out = S::of(sum >> 5);
        }
    }
    block
}

fn angle<S: Sample>(
    rows: &mut Rows<'_, S>,
    (x, y): (usize, usize),
    line: &[S; MOST],
    (side, mode, has_edges): (usize, u8, bool),
    depth: u8,
) {
    let mode = usize::from(mode);
    let is_down = mode >= 18;
    // those after the one straight down are as the ones before straight across
    let angle = if mode > 26 {
        ANGLES[34 - mode]
    } else {
        ANGLES[mode - 2]
    };
    let from = along(line, (side, mode, angle));
    let mut block = slanted(&from, side, angle);
    if angle == 0 && has_edges {
        let corner = 2 * side;
        let most = i32::from(S::most(depth));
        let first = from[side + 1].value();
        for at in 0..side {
            let other = line[if is_down {
                corner - 1 - at
            } else {
                corner + 1 + at
            }]
            .value();
            let value = first + ((other - line[corner].value()) >> 1);
            block[at * side] = S::of(value.clamp(0, most));
        }
    }
    for (row, out) in rows.from(x, y).take(side).enumerate() {
        if is_down {
            out[..side].copy_from_slice(&block[row * side..][..side]);
        } else {
            for (out, from) in out.iter_mut().zip(block.chunks(side)).take(side) {
                *out = from[row];
            }
        }
    }
}
