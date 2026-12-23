//! Turns coefficients into differences and adds them to the samples (7.13 of the specification).

use super::mode::{Kernel, Kernels};
use super::picture::Plane;
use super::sizes::Transform;

/// The same value of 8 rows or columns.
type Lane = [i32; 8];

const ZERO: Lane = [0; 8];

/// Where the samples of a transform are, and what they can be.
#[derive(Clone, Copy)]
pub(super) struct Target {
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) transform: Transform,
    pub(super) depth: u8,
}

impl Target {
    /// Bits rows are rounded by.
    fn row_shift(self) -> u32 {
        /// By the width, then the height.
        const SHIFTS: [[u8; 5]; 5] = [
            [0, 0, 1, 0, 0],
            [0, 1, 1, 2, 0],
            [1, 1, 2, 1, 2],
            [0, 2, 1, 2, 1],
            [0, 0, 2, 1, 2],
        ];
        let Transform { across, down } = self.transform;
        SHIFTS[usize::from(across)][usize::from(down)].into()
    }

    /// Whether one side is twice the other.
    fn is_oblong(self) -> bool {
        self.transform.across.abs_diff(self.transform.down) == 1
    }

    /// What values between both directions stay under.
    fn between(self) -> i32 {
        1 << (i32::from(self.depth) + 5).max(15)
    }

    fn most(self) -> i32 {
        (1 << self.depth) - 1
    }
}

/// Adds what `coefficients` stand for: rows of the transform's width, 32 at most.
pub(super) fn add(plane: &mut Plane, target: Target, kernels: Kernels, coefficients: &[i32]) {
    let width = target.transform.width();
    let stride = width.min(32);
    let mut middle = [0; 64 * 32];
    for (rows, out) in coefficients
        .chunks(8 * stride)
        .zip(middle.chunks_mut(8 * width))
    {
        target.across(kernels.across, rows, out);
    }
    let used = coefficients.len() / stride;
    for left in (0..width).step_by(8) {
        target.down(plane, kernels, &middle[..used * width], left);
    }
}

impl Target {
    /// Turns up to 8 rows of coefficients into rows of the transform's width.
    fn across(self, kernel: Kernel, rows: &[i32], out: &mut [i32]) {
        let width = self.transform.width();
        let stride = width.min(32);
        let mut lanes = [ZERO; 64];
        for (at, row) in rows.chunks_exact(stride).enumerate() {
            for (lane, &value) in lanes.iter_mut().zip(row) {
                lane[at] = value;
            }
        }
        if self.is_oblong() {
            for lane in &mut lanes[..stride] {
                *lane = lane.map(|value| scale(value, 2896));
            }
        }
        let range = i32::from(self.depth) + 8;
        inverse(&mut lanes, self.transform.across, kernel, range);
        let shift = self.row_shift();
        let limit = self.between();
        for (at, row) in out.chunks_exact_mut(width).enumerate() {
            for (value, lane) in row.iter_mut().zip(&lanes) {
                *value = round(lane[at], shift).clamp(-limit, limit - 1);
            }
        }
    }

    /// Turns up to 8 columns of those rows into differences, and adds them.
    fn down(self, plane: &mut Plane, kernels: Kernels, rows: &[i32], left: usize) {
        let (width, height) = (self.transform.width(), self.transform.height());
        let len = width.min(8);
        let mut lanes = [ZERO; 64];
        for (lane, row) in lanes.iter_mut().zip(rows.chunks_exact(width)) {
            lane[..len].copy_from_slice(&row[left..left + len]);
        }
        let range = (i32::from(self.depth) + 6).max(16);
        inverse(&mut lanes, self.transform.down, kernels.down, range);
        let lanes = &mut lanes[..height];
        if kernels.down == Kernel::Flipped {
            lanes.reverse();
        }
        let mut x = self.x + left;
        if kernels.across == Kernel::Flipped {
            for lane in lanes.iter_mut() {
                lane[..len].reverse();
            }
            x = self.x + width - len - left;
        }
        for (at, lane) in lanes.iter().enumerate() {
            let row = plane.row_mut(x, self.y + at, len);
            for (out, &value) in row.iter_mut().zip(lane) {
                let sum = i32::from(*out) + round(value, 4);
                *out = sum.clamp(0, self.most()) as u16;
            }
        }
    }
}

/// [`add`] for a DCT with only its first coefficient: all samples change alike.
pub(super) fn add_flat(plane: &mut Plane, target: Target, coefficient: i32) {
    let limit = target.between();
    let mut value = coefficient;
    if target.is_oblong() {
        value = scale(value, 2896);
    }
    value = round(scale(value, 2896), target.row_shift()).clamp(-limit, limit - 1);
    let value = round(scale(value, 2896), 4);
    for row in 0..target.transform.height() {
        for out in plane.row_mut(target.x, target.y + row, target.transform.width()) {
            *out = (i32::from(*out) + value).clamp(0, target.most()) as u16;
        }
    }
}

/// [`add`] for 4 by 4 samples coded without loss, a Walsh-Hadamard transform.
pub(super) fn add_lossless(plane: &mut Plane, target: Target, coefficients: &[i32]) {
    let mut values = [[0; 4]; 4];
    for (row, coefficients) in values.iter_mut().zip(coefficients.as_chunks().0) {
        *row = hadamard(coefficients.map(|value| value >> 2));
    }
    for at in 0..4 {
        let column = hadamard(values.map(|row| row[at]));
        for (row, value) in values.iter_mut().zip(column) {
            row[at] = value;
        }
    }
    for (at, row) in values.iter().enumerate() {
        let out = plane.row_mut(target.x, target.y + at, 4);
        for (out, &value) in out.iter_mut().zip(row) {
            *out = (i32::from(*out).wrapping_add(value)).clamp(0, target.most()) as u16;
        }
    }
}

fn hadamard([a, c, d, b]: [i32; 4]) -> [i32; 4] {
    let (a, d) = (a.wrapping_add(c), d.wrapping_sub(b));
    let half = a.wrapping_sub(d) >> 1;
    let (b, c) = (half.wrapping_sub(b), half.wrapping_sub(c));
    [a.wrapping_sub(b), b, c, d.wrapping_add(c)]
}

#[inline(always)]
fn round(value: i32, shift: u32) -> i32 {
    value.wrapping_add((1 << shift) >> 1) >> shift
}

/// `value` times a factor of 4096ths.
#[inline(always)]
fn scale(value: i32, factor: i32) -> i32 {
    round(value.wrapping_mul(factor), 12)
}

/// One direction of 8 rows or columns, `size` a power of two over 4, clamped to `range` bits.
fn inverse(lanes: &mut [Lane; 64], size: u8, kernel: Kernel, range: i32) {
    let mut steps = Steps {
        lanes,
        most: (1 << (range - 1)) - 1,
    };
    match (kernel, size) {
        (Kernel::Dct, 0) => steps.dct::<2>(),
        (Kernel::Dct, 1) => steps.dct::<3>(),
        (Kernel::Dct, 2) => steps.dct::<4>(),
        (Kernel::Dct, 3) => steps.dct::<5>(),
        (Kernel::Dct, _) => steps.dct::<6>(),
        (Kernel::Identity, _) => identity(lanes, size),
        (_, 0) => adst_4(lanes),
        (_, 1) => steps.adst_8(),
        _ => steps.adst_16(),
    }
}

fn identity(lanes: &mut [Lane; 64], size: u8) {
    let lanes = &mut lanes[..4 << size];
    for lane in lanes {
        *lane = lane.map(|value| match size {
            // times the root of 2, and twice that, with the whole part apart to stay in range
            0 => value.wrapping_add(scale(value, 1697)),
            1 => value.wrapping_mul(2),
            2 => value.wrapping_mul(2).wrapping_add(scale(value, 3394)),
            _ => value.wrapping_mul(4),
        });
    }
}

fn adst_4(lanes: &mut [Lane; 64]) {
    const SINES: [i32; 4] = [1321, 2482, 3344, 3803];
    for at in 0..8 {
        let [a, b, c, d] = [0, 1, 2, 3].map(|lane| lanes[lane][at]);
        let times = |value: i32, sine: usize| value.wrapping_mul(SINES[sine]);
        let first = times(a, 0)
            .wrapping_add(times(c, 3))
            .wrapping_add(times(d, 1));
        let second = times(a, 1)
            .wrapping_sub(times(c, 0))
            .wrapping_sub(times(d, 3));
        let third = times(b, 2);
        let sum = times(a.wrapping_sub(c).wrapping_add(d), 2);
        lanes[0][at] = round(first.wrapping_add(third), 12);
        lanes[1][at] = round(second.wrapping_add(third), 12);
        lanes[2][at] = round(sum, 12);
        lanes[3][at] = round(first.wrapping_add(second).wrapping_sub(third), 12);
    }
}

/// 4096 times the cosine of each 128th of a half turn, up to a quarter.
static COSINES: [i32; 65] = [
    4096, 4095, 4091, 4085, 4076, 4065, 4052, 4036, 4017, 3996, 3973, 3948, 3920, 3889, 3857, 3822,
    3784, 3745, 3703, 3659, 3612, 3564, 3513, 3461, 3406, 3349, 3290, 3229, 3166, 3102, 3035, 2967,
    2896, 2824, 2751, 2675, 2598, 2520, 2440, 2359, 2276, 2191, 2106, 2019, 1931, 1842, 1751, 1660,
    1567, 1474, 1380, 1285, 1189, 1092, 995, 897, 799, 700, 601, 501, 401, 301, 201, 101, 0,
];

#[inline(always)]
fn cosine(angle: i32) -> i32 {
    let angle = (angle & 255) as usize;
    match angle {
        0..=64 => COSINES[angle],
        65..=128 => -COSINES[128 - angle],
        129..=192 => -COSINES[angle - 128],
        _ => COSINES[256 - angle],
    }
}

/// The lowest `bits` of `value`, the other way around.
#[inline(always)]
const fn reversed(bits: u32, value: usize) -> usize {
    value.reverse_bits() >> (usize::BITS - bits)
}

/// The steps transforms are made of.
struct Steps<'a> {
    lanes: &'a mut [Lane; 64],
    most: i32,
}

impl Steps<'_> {
    /// Turns two values by an angle.
    #[inline(always)]
    fn turn(&mut self, a: usize, b: usize, angle: i32) {
        let (cosine, sine) = (cosine(angle), cosine(angle - 64));
        let (first, second) = (self.lanes[a], self.lanes[b]);
        for at in 0..8 {
            let (x, y) = (first[at], second[at]);
            self.lanes[a][at] = round(
                x.wrapping_mul(cosine).wrapping_sub(y.wrapping_mul(sine)),
                12,
            );
            self.lanes[b][at] = round(
                x.wrapping_mul(sine).wrapping_add(y.wrapping_mul(cosine)),
                12,
            );
        }
    }

    /// [`turn`](Self::turn), then swaps them.
    #[inline(always)]
    fn turn_over(&mut self, a: usize, b: usize, angle: i32) {
        self.turn(a, b, angle);
        self.lanes.swap(a, b);
    }

    /// Puts the sum at `a` and the difference at `b`.
    #[inline(always)]
    fn sum(&mut self, a: usize, b: usize) {
        let (first, second) = (self.lanes[a], self.lanes[b]);
        let most = self.most;
        for at in 0..8 {
            let (x, y) = (first[at], second[at]);
            self.lanes[a][at] = x.wrapping_add(y).clamp(-most - 1, most);
            self.lanes[b][at] = x.wrapping_sub(y).clamp(-most - 1, most);
        }
    }

    /// [`sum`](Self::sum), the other way around if `over`.
    #[inline(always)]
    fn sum_over(&mut self, a: usize, b: usize, over: bool) {
        if over {
            self.sum(b, a);
        } else {
            self.sum(a, b);
        }
    }

    /// An inverse DCT of 2 to the `N` values (7.13.2.3). Its first half is a DCT of half the size,
    /// so the steps are done size by size.
    #[inline(always)]
    fn dct<const N: u32>(&mut self) {
        for at in 0..1 << N {
            let other = reversed(N, at);
            if other > at {
                self.lanes.swap(at, other);
            }
        }
        self.turn_over(0, 1, 32);
        self.turn(2, 3, 48);
        self.mirror(0, 4);
        if N >= 3 {
            self.dct_from_4();
            self.mirror(0, 8);
        }
        if N >= 4 {
            self.dct_from_8();
            self.mirror(0, 16);
        }
        if N >= 5 {
            self.dct_from_16();
            self.mirror(0, 32);
        }
        if N == 6 {
            self.dct_from_32();
            self.mirror(0, 64);
        }
    }

    #[inline(always)]
    fn dct_from_4(&mut self) {
        self.turn(4, 7, 56);
        self.turn(5, 6, 24);
        self.sum(4, 5);
        self.sum(7, 6);
        self.turn_over(6, 5, 32);
    }

    #[inline(always)]
    fn dct_from_8(&mut self) {
        for i in 0..4 {
            self.turn(8 + i, 15 - i, 12 + ((reversed(2, 3 - i) as i32) << 4));
        }
        for i in 0..4 {
            self.sum_over(8 + 2 * i, 9 + 2 * i, i & 1 == 1);
        }
        self.turn_over(14, 9, 48);
        self.turn_over(13, 10, 112);
        self.sum(8, 11);
        self.sum(9, 10);
        self.sum_over(12, 15, true);
        self.sum_over(13, 14, true);
        self.turn_over(13, 10, 32);
        self.turn_over(12, 11, 32);
    }

    #[inline(always)]
    fn dct_from_16(&mut self) {
        for i in 0..8 {
            self.turn(16 + i, 31 - i, 6 + ((reversed(3, 7 - i) as i32) << 3));
        }
        for i in 0..8 {
            self.sum_over(16 + 2 * i, 17 + 2 * i, i & 1 == 1);
        }
        for (i, j) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let angle = 24 + ((j as i32) << 6) + ((1 - i as i32) << 5);
            self.turn_over(30 - 4 * i - j, 17 + 4 * i + j, angle);
        }
        for i in 0..8 {
            let (i, j) = (i / 2, i % 2);
            self.sum_over(16 + 4 * i + j, 19 + 4 * i - j, i & 1 == 1);
        }
        for i in 0..4 {
            self.turn_over(29 - i, 18 + i, 48 + (i as i32 >> 1) * 64);
        }
        for i in 0..8 {
            let (i, j) = (i / 4, i % 4);
            self.sum_over(16 + i * 8 + j, 23 + i * 8 - j, i == 1);
        }
        for i in 0..4 {
            self.turn_over(27 - i, 20 + i, 32);
        }
    }

    #[inline(always)]
    fn dct_from_32(&mut self) {
        for i in 0..16 {
            self.turn(32 + i, 63 - i, 63 - 4 * reversed(4, i) as i32);
        }
        for i in 0..16 {
            self.sum_over(32 + i * 2, 33 + i * 2, i & 1 == 1);
        }
        for i in 0..8 {
            let (i, j) = (i / 2, i % 2);
            let angle = 60 - 16 * reversed(2, i) as i32 + 64 * j as i32;
            self.turn_over(62 - i * 4 - j, 33 + i * 4 + j, angle);
        }
        for i in 0..16 {
            let (i, j) = (i / 2, i % 2);
            self.sum_over(32 + i * 4 + j, 35 + i * 4 - j, i & 1 == 1);
        }
        for i in 0..8 {
            let (i, j) = (i / 4, i % 4);
            let angle = 56 - i as i32 * 32 + (j as i32 >> 1) * 64;
            self.turn_over(61 - i * 8 - j, 34 + i * 8 + j, angle);
        }
        for i in 0..16 {
            let (i, j) = (i / 4, i % 4);
            self.sum_over(32 + 8 * i + j, 39 + 8 * i - j, i & 1 == 1);
        }
        for i in 0..4 {
            self.turn_over(59 - i, 36 + i, 48);
            self.turn_over(55 - i, 40 + i, 112);
        }
        for i in 0..8 {
            self.sum(32 + i, 47 - i);
            self.sum(63 - i, 48 + i);
        }
        for i in 0..8 {
            self.turn_over(55 - i, 40 + i, 32);
        }
    }

    /// Sums each of `len` values from `first` with the one as far from the end.
    #[inline(always)]
    fn mirror(&mut self, first: usize, len: usize) {
        for at in 0..len / 2 {
            self.sum(first + at, first + len - 1 - at);
        }
    }

    /// The order an ADST of `len` values takes them in.
    #[inline(always)]
    fn adst_order(&mut self, len: usize) {
        let from = *self.lanes;
        for (at, lane) in self.lanes[..len].iter_mut().enumerate() {
            *lane = from[if at & 1 == 1 { at - 1 } else { len - at - 1 }];
        }
    }

    /// The order it leaves them in, every other one negative.
    #[inline(always)]
    fn adst_finish(&mut self, bits: u32) {
        let from = *self.lanes;
        for (at, lane) in self.lanes[..1 << bits].iter_mut().enumerate() {
            let bit = |place: usize| at >> place & 1;
            let place =
                (bit(0) ^ bit(1)) << 3 | (bit(1) ^ bit(2)) << 2 | (bit(2) ^ bit(3)) << 1 | bit(3);
            *lane = from[place >> (4 - bits)];
            if at & 1 == 1 {
                *lane = lane.map(i32::wrapping_neg);
            }
        }
    }

    /// Sums each value with the one `by` after it, in runs of twice as many.
    #[inline(always)]
    fn sum_apart(&mut self, len: usize, by: usize) {
        for run in (0..len).step_by(2 * by) {
            for at in run..run + by {
                self.sum(at, at + by);
            }
        }
    }

    fn adst_8(&mut self) {
        self.adst_order(8);
        for i in 0..4 {
            self.turn_over(2 * i, 2 * i + 1, 60 - 16 * i as i32);
        }
        self.sum_apart(8, 4);
        self.turn_over(4, 5, 48);
        self.turn_over(7, 6, 16);
        self.sum_apart(8, 2);
        self.turn_over(2, 3, 32);
        self.turn_over(6, 7, 32);
        self.adst_finish(3);
    }

    fn adst_16(&mut self) {
        self.adst_order(16);
        for i in 0..8 {
            self.turn_over(2 * i, 2 * i + 1, 62 - 8 * i as i32);
        }
        self.sum_apart(16, 8);
        self.turn_over(8, 9, 56);
        self.turn_over(13, 12, 8);
        self.turn_over(10, 11, 24);
        self.turn_over(15, 14, 40);
        self.sum_apart(16, 4);
        for j in [0, 8] {
            self.turn_over(4 + j, 5 + j, 48);
            self.turn_over(7 + j, 6 + j, 16);
        }
        self.sum_apart(16, 2);
        for i in 0..4 {
            self.turn_over(2 + 4 * i, 3 + 4 * i, 32);
        }
        self.adst_finish(4);
    }
}
