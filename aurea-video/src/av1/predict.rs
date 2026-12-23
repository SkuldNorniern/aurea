//! Predicts samples from those around them (7.11.2 of the specification).

use super::mode::Mode;
use super::picture::Plane;
use super::sizes::Transform;

/// Where the samples beside the first are in an [`Edge`]. There are some before it.
const START: usize = 16;

/// The samples above or at the left, the corner before the first.
pub(super) type Edge = [u16; START + 128 + 16];

/// What is predicted, and from what.
pub(super) struct Area {
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) transform: Transform,
    /// Whether there are samples above and at the left.
    pub(super) above: bool,
    pub(super) left: bool,
    /// Whether those go on to the right and down.
    pub(super) above_right: bool,
    pub(super) below_left: bool,
    /// Samples of the plane.
    pub(super) width: usize,
    pub(super) height: usize,
    /// Bits of a sample.
    pub(super) depth: u8,
}

/// The direction to predict in.
#[derive(Clone, Copy)]
pub(super) struct Direction {
    /// In degrees, 90 from above and 180 from the left.
    pub(super) angle: i32,
    /// Whether the edges are filtered, and if so, whether a smooth block is beside this one.
    pub(super) filter: Option<bool>,
}

/// Predicts from the edges.
pub(super) struct Predictor<'a> {
    area: &'a Area,
    above: Edge,
    left: Edge,
    width: usize,
    height: usize,
}

impl<'a> Predictor<'a> {
    /// Takes the samples around `area`, as many as a prediction in the direction of `angle` needs.
    pub(super) fn new(plane: &Plane, area: &'a Area, angle: Option<i32>) -> Self {
        let (width, height) = (area.transform.width(), area.transform.height());
        let (x, y) = (area.x, area.y);
        let middle = 1 << (area.depth - 1);
        let mut above = [0; START + 128 + 16];
        let mut left = [0; START + 128 + 16];
        let corner = match (area.above, area.left) {
            (true, true) => plane.at(x - 1, y - 1),
            (true, false) => plane.at(x, y - 1),
            (false, true) => plane.at(x - 1, y),
            (false, false) => middle,
        };
        above[START - 1] = corner;
        left[START - 1] = corner;
        let more = |on: bool, side| if on { side } else { 0 };
        let len = width + more(angle.is_some_and(|angle| angle < 90), height);
        let out = &mut above[START..][..len];
        if area.above {
            let end = if area.above_right { 2 * width } else { width };
            let seen = end.min(area.width - x).min(len);
            out[..seen].copy_from_slice(plane.row(x, y - 1, seen));
            let last = out[seen - 1];
            out[seen..].fill(last);
        } else {
            out.fill(if area.left { corner } else { middle - 1 });
        }
        let len = height + more(angle.is_some_and(|angle| angle > 180), width);
        let out = &mut left[START..][..len];
        if area.left {
            let end = if area.below_left { 2 * height } else { height };
            let seen = end.min(area.height - y).min(len);
            let samples = plane.samples[y * plane.stride + x - 1..].iter();
            for (out, &sample) in out[..seen].iter_mut().zip(samples.step_by(plane.stride)) {
                *out = sample;
            }
            let last = out[seen - 1];
            out[seen..].fill(last);
        } else {
            out.fill(if area.above { corner } else { middle + 1 });
        }
        Self {
            area,
            above,
            left,
            width,
            height,
        }
    }

    fn above(&self) -> &[u16] {
        &self.above[START..][..self.width]
    }

    fn left(&self) -> &[u16] {
        &self.left[START..][..self.height]
    }

    /// The rows to predict, with the sample at the left of each.
    fn rows<'b>(&'b self, plane: &'b mut Plane) -> impl Iterator<Item = (&'b mut [u16], u16)> {
        let samples = &mut plane.samples[self.area.y * plane.stride..];
        let rows = samples.chunks_mut(plane.stride);
        let (x, width) = (self.area.x, self.width);
        rows.map(move |row| &mut row[x..x + width])
            .zip(self.left().iter().copied())
    }

    /// Predicts without a direction.
    pub(super) fn predict(&self, plane: &mut Plane, mode: Mode) {
        match mode {
            Mode::Smooth => self.smooth(plane),
            Mode::SmoothVertical => self.smooth_vertical(plane),
            Mode::SmoothHorizontal => self.smooth_horizontal(plane),
            Mode::Paeth => self.paeth(plane),
            _ => self.average(plane),
        }
    }

    fn average(&self, plane: &mut Plane) {
        let sum = |edge: &[u16]| edge.iter().map(|&sample| u32::from(sample)).sum::<u32>();
        let (width, height) = (self.width as u32, self.height as u32);
        let (sum, count) = match (self.area.above, self.area.left) {
            (true, true) => (sum(self.above()) + sum(self.left()), width + height),
            (true, false) => (sum(self.above()), width),
            (false, true) => (sum(self.left()), height),
            (false, false) => (1 << (self.area.depth - 1), 1),
        };
        let average = ((sum + count / 2) / count) as u16;
        for (row, _) in self.rows(plane) {
            row.fill(average);
        }
    }

    fn smooth(&self, plane: &mut Plane) {
        let (above, left) = (self.above(), self.left());
        let across = weights(self.width);
        let right = u32::from(above[self.width - 1]);
        let below = u32::from(left[self.height - 1]);
        for ((row, left), &down) in self.rows(plane).zip(weights(self.height)) {
            let (left, down) = (u32::from(left), u32::from(down));
            let fixed = (256 - down) * below + 256;
            for ((out, &above), &across) in row.iter_mut().zip(above).zip(across) {
                let across = u32::from(across);
                let sum = down * u32::from(above) + across * left + (256 - across) * right;
                *out = ((sum + fixed) >> 9) as u16;
            }
        }
    }

    fn smooth_vertical(&self, plane: &mut Plane) {
        let above = self.above();
        let below = u32::from(self.left()[self.height - 1]);
        for ((row, _), &down) in self.rows(plane).zip(weights(self.height)) {
            let down = u32::from(down);
            let fixed = (256 - down) * below + 128;
            for (out, &above) in row.iter_mut().zip(above) {
                *out = ((down * u32::from(above) + fixed) >> 8) as u16;
            }
        }
    }

    fn smooth_horizontal(&self, plane: &mut Plane) {
        let across = weights(self.width);
        let right = u32::from(self.above()[self.width - 1]);
        for (row, left) in self.rows(plane) {
            for (out, &across) in row.iter_mut().zip(across) {
                let across = u32::from(across);
                *out = ((across * u32::from(left) + (256 - across) * right + 128) >> 8) as u16;
            }
        }
    }

    /// Takes the sample above, at the left or in the corner, whichever is nearest their plane.
    fn paeth(&self, plane: &mut Plane) {
        let above = self.above();
        let corner = i32::from(self.above[START - 1]);
        for (row, left) in self.rows(plane) {
            let left = i32::from(left);
            for (out, &above) in row.iter_mut().zip(above) {
                let above = i32::from(above);
                let to_left = (above - corner).abs();
                let to_above = (left - corner).abs();
                let to_corner = (above + left - 2 * corner).abs();
                *out = if to_left <= to_above && to_left <= to_corner {
                    left
                } else if to_above <= to_corner {
                    above
                } else {
                    corner
                } as u16;
            }
        }
    }

    /// Predicts 4 by 2 samples from those around them, then the next from these.
    pub(super) fn recursive(&self, plane: &mut Plane, filter: u8) {
        let taps = &RECURSIVE[usize::from(filter)];
        let most = (1 << self.area.depth) - 1;
        let (x, y) = (self.area.x, self.area.y);
        for down in (0..self.height).step_by(2) {
            // the row above, with the corner
            let mut above = [0_u16; 65];
            if down == 0 {
                above[..=self.width].copy_from_slice(&self.above[START - 1..][..=self.width]);
            } else {
                above[0] = self.left[START + down - 1];
                above[1..=self.width].copy_from_slice(plane.row(x, y + down - 1, self.width));
            }
            let mut beside = [self.left[START + down], self.left[START + down + 1]];
            for across in (0..self.width).step_by(4) {
                let mut near = [0; 7];
                near[..5].copy_from_slice(&above[across..across + 5]);
                near[5..].copy_from_slice(&beside);
                for (half, taps) in taps.as_chunks::<4>().0.iter().enumerate() {
                    let out = plane.row_mut(x + across, y + down + half, 4);
                    for (out, taps) in out.iter_mut().zip(taps) {
                        let near = near.iter().map(|&sample| i32::from(sample));
                        let sum: i32 = near
                            .zip(taps)
                            .map(|(near, &tap)| near * i32::from(tap))
                            .sum();
                        *out = signed_round(sum, 4).clamp(0, most) as u16;
                    }
                    beside[half] = out[3];
                }
            }
        }
    }

    /// Predicts along a line.
    pub(super) fn directional(&mut self, plane: &mut Plane, direction: Direction) {
        let angle = direction.angle;
        let mut finer = [false; 2];
        if let Some(smooth) = direction.filter {
            self.filter(angle, smooth);
            finer = self.refine(angle, smooth);
        }
        let [above, left] = finer.map(usize::from);
        match angle {
            ..90 => {
                let step = slope(angle);
                for (at, (row, _)) in self.rows(plane).enumerate() {
                    self.along(&self.above, row, (at + 1) * step, above);
                }
            }
            90 => {
                for (row, _) in self.rows(plane) {
                    row.copy_from_slice(self.above());
                }
            }
            91..180 => self.between(plane, angle, [above, left]),
            180 => {
                for (row, left) in self.rows(plane) {
                    row.fill(left);
                }
            }
            _ => {
                let step = slope(270 - angle);
                let mut column = [0; 64];
                for x in 0..self.width {
                    let column = &mut column[..self.height];
                    self.along(&self.left, column, (x + 1) * step, left);
                    for ((row, _), &sample) in self.rows(plane).zip(&*column) {
                        row[x] = sample;
                    }
                }
            }
        }
    }

    /// Predicts a line from an edge it runs along, `at` 64ths of a sample in.
    fn along(&self, edge: &Edge, out: &mut [u16], at: usize, finer: usize) {
        let end = (self.width + self.height - 1) << finer;
        let first = at >> (6 - finer);
        let part = ((at << finer) >> 1 & 31) as u32;
        let edge = &edge[START..];
        let last = edge[end];
        let count = (end.saturating_sub(first))
            .div_ceil(1 << finer)
            .min(out.len());
        let (seen, rest) = out.split_at_mut(count);
        rest.fill(last);
        if seen.is_empty() {
            return;
        }
        let edge = &edge[first..=end];
        if finer == 0 {
            for (out, pair) in seen.iter_mut().zip(edge.windows(2)) {
                *out = blend(pair, part);
            }
        } else {
            for (out, pair) in seen.iter_mut().zip(edge.windows(2).step_by(2)) {
                *out = blend(pair, part);
            }
        }
    }

    /// Predicts from both edges, the line between them.
    fn between(&self, plane: &mut Plane, angle: i32, [above, left]: [usize; 2]) {
        let (across, down) = (slope(180 - angle), slope(angle - 90));
        for (y, (row, _)) in self.rows(plane).enumerate() {
            let back = (y + 1) * across;
            // where the line passes the corner
            let first = ((back - 1) >> 6).min(self.width);
            let (from_left, from_above) = row.split_at_mut(first);
            for (x, out) in from_left.iter_mut().enumerate() {
                let at = (y << 6) as i32 - ((x + 1) * down) as i32;
                let place = (START as i32 + (at >> (6 - left))) as usize;
                let part = ((at << left) >> 1 & 31) as u32;
                *out = blend(&self.left[place..place + 2], part);
            }
            if from_above.is_empty() {
                continue;
            }
            let at = (first << 6) as i32 - back as i32;
            let place = (START as i32 + (at >> (6 - above))) as usize;
            let part = ((at << above) >> 1 & 31) as u32;
            let pairs = self.above[place..].windows(2).step_by(1 << above);
            for (out, pair) in from_above.iter_mut().zip(pairs) {
                *out = blend(pair, part);
            }
        }
    }

    /// Smooths the edges.
    fn filter(&mut self, angle: i32, smooth: bool) {
        if angle == 90 || angle == 180 {
            return;
        }
        let (width, height) = (self.width, self.height);
        let sum = width + height;
        if angle > 90 && angle < 180 && sum >= 24 {
            let [left, corner, above] =
                [self.left[START], self.above[START - 1], self.above[START]].map(u32::from);
            let corner = ((left * 5 + corner * 6 + above * 5 + 8) >> 4) as u16;
            self.left[START - 1] = corner;
            self.above[START - 1] = corner;
        }
        if self.area.above {
            let more = if angle < 90 { height } else { 0 };
            let len = width.min(self.area.width - self.area.x) + more;
            smoothen(&mut self.above, len, strength(sum, smooth, angle - 90));
        }
        if self.area.left {
            let more = if angle > 180 { width } else { 0 };
            let len = height.min(self.area.height - self.area.y) + more;
            smoothen(&mut self.left, len, strength(sum, smooth, angle - 180));
        }
    }

    /// Puts samples between those of the edges of small blocks. Tells for which.
    fn refine(&mut self, angle: i32, smooth: bool) -> [bool; 2] {
        let sum = self.width + self.height;
        let finer = |from: i32| {
            let by = (angle - from).abs();
            by > 0 && by < 40 && sum <= if smooth { 8 } else { 16 }
        };
        let most = (1 << self.area.depth) - 1;
        let refined = [finer(90), finer(180)];
        if refined[0] {
            let more = if angle < 90 { self.height } else { 0 };
            double(&mut self.above, self.width + more, most);
        }
        if refined[1] {
            let more = if angle > 180 { self.width } else { 0 };
            double(&mut self.left, self.height + more, most);
        }
        refined
    }
}

#[inline(always)]
fn blend(pair: &[u16], part: u32) -> u16 {
    ((u32::from(pair[0]) * (32 - part) + u32::from(pair[1]) * part + 16) >> 5) as u16
}

/// `value` over a power of two, halves away from 0.
#[inline(always)]
pub(super) fn signed_round(value: i32, shift: u32) -> i32 {
    let half = 1 << (shift - 1);
    if value < 0 {
        -((half - value) >> shift)
    } else {
        (value + half) >> shift
    }
}

/// How strongly an edge is smoothed when the line is `by` degrees off its normal.
fn strength(sum: usize, smooth: bool, by: i32) -> usize {
    let by = by.abs();
    // from how many degrees each strength is taken
    let from = match (smooth, sum) {
        (false, ..=8) => [56, 180, 180],
        (false, ..=16) => [40, 180, 180],
        (false, ..=24) => [8, 16, 32],
        (false, ..=32) => [0, 4, 32],
        (true, ..=8) => [40, 64, 180],
        (true, ..=16) => [20, 48, 180],
        (true, ..=24) => [4, 4, 4],
        _ => [0; 3],
    };
    from.iter().filter(|&&from| by >= from).count()
}

/// Smooths `len` samples of an edge. The corner stays.
fn smoothen(edge: &mut Edge, len: usize, strength: usize) {
    const TAPS: [[u32; 3]; 3] = [[8, 4, 0], [6, 5, 0], [4, 4, 2]];
    let Some(taps) = strength.checked_sub(1).map(|at| TAPS[at]) else {
        return;
    };
    // the first and the last again beyond the ends
    let mut from = [0; 133];
    from[2..len + 3].copy_from_slice(&edge[START - 1..START + len]);
    let corner = from[2];
    from[..2].fill(corner);
    let last = from[len + 2];
    from[len + 3..len + 5].fill(last);
    for (out, near) in edge[START..START + len]
        .iter_mut()
        .zip(from[1..].windows(5))
    {
        let near: [u32; 5] = [0, 1, 2, 3, 4].map(|at| u32::from(near[at]));
        let sum = near[2] * taps[0] + (near[1] + near[3]) * taps[1] + (near[0] + near[4]) * taps[2];
        *out = ((sum + 8) >> 4) as u16;
    }
}

/// Puts a sample before each of `len`, and before the corner.
fn double(edge: &mut Edge, len: usize, most: i32) {
    let mut from = [0; 35];
    from[1..len + 2].copy_from_slice(&edge[START - 1..START + len]);
    from[0] = from[1];
    from[len + 2] = from[len + 1];
    edge[START - 2] = from[0];
    for (at, near) in from[..len + 3].windows(4).enumerate() {
        let [a, b, c, d] = [0, 1, 2, 3].map(|at| i32::from(near[at]));
        let between = (9 * (b + c) - a - d + 8) >> 4;
        edge[START + 2 * at - 1] = between.clamp(0, most) as u16;
        edge[START + 2 * at] = near[2];
    }
}

/// 64ths of a sample a line moves with each row, `angle` degrees off the edge.
fn slope(angle: i32) -> usize {
    /// For each 3 degrees. Those between are not used.
    const SLOPES: [u16; 30] = [
        0, 1023, 547, 372, 273, 215, 178, 151, 132, 116, 102, 0, 90, 80, 71, 64, 57, 51, 45, 40,
        35, 31, 27, 23, 19, 15, 0, 11, 7, 3,
    ];
    SLOPES[angle as usize / 3].into()
}

fn weights(len: usize) -> &'static [u8] {
    match len {
        4 => &WEIGHTS_4,
        8 => &WEIGHTS_8,
        16 => &WEIGHTS_16,
        32 => &WEIGHTS_32,
        _ => &WEIGHTS_64,
    }
}

static WEIGHTS_4: [u8; 4] = [255, 149, 85, 64];
static WEIGHTS_8: [u8; 8] = [255, 197, 146, 105, 73, 50, 37, 32];
static WEIGHTS_16: [u8; 16] = [
    255, 225, 196, 170, 145, 123, 102, 84, 68, 54, 43, 33, 26, 20, 17, 16,
];
static WEIGHTS_32: [u8; 32] = [
    255, 240, 225, 210, 196, 182, 169, 157, 145, 133, 122, 111, 101, 92, 83, 74, 66, 59, 52, 45,
    39, 34, 29, 25, 21, 17, 14, 12, 10, 9, 8, 8,
];
static WEIGHTS_64: [u8; 64] = [
    255, 248, 240, 233, 225, 218, 210, 203, 196, 189, 182, 176, 169, 163, 156, 150, 144, 138, 133,
    127, 121, 116, 111, 106, 101, 96, 91, 86, 82, 77, 73, 69, 65, 61, 57, 54, 50, 47, 44, 41, 38,
    35, 32, 29, 27, 25, 22, 20, 18, 16, 15, 13, 12, 10, 9, 8, 7, 6, 6, 5, 5, 4, 4, 4,
];

/// For each filter and each of the 4 by 2 samples: the taps for the corner, the four above and the
/// two at the left.
static RECURSIVE: [[[i8; 7]; 8]; 5] = [
    [
        [-6, 10, 0, 0, 0, 12, 0],
        [-5, 2, 10, 0, 0, 9, 0],
        [-3, 1, 1, 10, 0, 7, 0],
        [-3, 1, 1, 2, 10, 5, 0],
        [-4, 6, 0, 0, 0, 2, 12],
        [-3, 2, 6, 0, 0, 2, 9],
        [-3, 2, 2, 6, 0, 2, 7],
        [-3, 1, 2, 2, 6, 3, 5],
    ],
    [
        [-10, 16, 0, 0, 0, 10, 0],
        [-6, 0, 16, 0, 0, 6, 0],
        [-4, 0, 0, 16, 0, 4, 0],
        [-2, 0, 0, 0, 16, 2, 0],
        [-10, 16, 0, 0, 0, 0, 10],
        [-6, 0, 16, 0, 0, 0, 6],
        [-4, 0, 0, 16, 0, 0, 4],
        [-2, 0, 0, 0, 16, 0, 2],
    ],
    [
        [-8, 8, 0, 0, 0, 16, 0],
        [-8, 0, 8, 0, 0, 16, 0],
        [-8, 0, 0, 8, 0, 16, 0],
        [-8, 0, 0, 0, 8, 16, 0],
        [-4, 4, 0, 0, 0, 0, 16],
        [-4, 0, 4, 0, 0, 0, 16],
        [-4, 0, 0, 4, 0, 0, 16],
        [-4, 0, 0, 0, 4, 0, 16],
    ],
    [
        [-2, 8, 0, 0, 0, 10, 0],
        [-1, 3, 8, 0, 0, 6, 0],
        [-1, 2, 3, 8, 0, 4, 0],
        [0, 1, 2, 3, 8, 2, 0],
        [-1, 4, 0, 0, 0, 3, 10],
        [-1, 3, 4, 0, 0, 4, 6],
        [-1, 2, 3, 4, 0, 4, 4],
        [-1, 2, 2, 3, 4, 3, 3],
    ],
    [
        [-12, 14, 0, 0, 0, 14, 0],
        [-10, 0, 14, 0, 0, 12, 0],
        [-9, 0, 0, 14, 0, 11, 0],
        [-8, 0, 0, 0, 14, 10, 0],
        [-10, 12, 0, 0, 0, 0, 14],
        [-9, 1, 12, 0, 0, 0, 12],
        [-8, 0, 0, 12, 0, 1, 11],
        [-7, 0, 0, 1, 12, 1, 9],
    ],
];
