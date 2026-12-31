//! Turns coefficients into differences and adds them to the samples (7.13 of the specification).

use core::array;

use super::canvas::Canvas;
use super::mode::{Kernel, Kernels};
use super::sizes::Transform;
use crate::common::lane::{Lane, Samples, Short, round};
use crate::common::sample::{Sample, by_eight};

/// Room for a transform while it is done.
pub(super) struct Room<T> {
    /// Rows that are done, in parts 8 wide.
    middle: [[T; 32]; 8],
    lanes: [T; 64],
}

impl<T: Lane> Room<T> {
    pub(super) fn new() -> Self {
        Self {
            middle: [[T::zero(); 32]; 8],
            lanes: [T::zero(); 64],
        }
    }
}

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

    fn most(self) -> u16 {
        (1 << self.depth) - 1
    }
}

/// Adds what `coefficients` stand for: rows of the transform's width, 32 at most.
pub(super) fn add<S: Sample, T: Lane>(
    plane: &mut Canvas<'_, S>,
    target: Target,
    kernels: Kernels,
    coefficients: &[i32],
    room: &mut Room<T>,
) {
    let stride = target.transform.width().min(32);
    for (at, rows) in coefficients.chunks(8 * stride).enumerate() {
        target.across(kernels.across, rows, 8 * at, room);
    }
    let used = coefficients.len() / stride;
    for part in 0..target.transform.width().div_ceil(8) {
        target.down(plane, kernels.down, part, used, room);
    }
}

impl Target {
    /// Transforms up to 8 rows of coefficients, the first of them `top`.
    fn across<T: Lane>(self, kernel: Kernel, rows: &[i32], top: usize, room: &mut Room<T>) {
        let width = self.transform.width();
        let stride = width.min(32);
        let lanes = &mut room.lanes;
        for (part, lanes) in lanes[..width].chunks_mut(8).enumerate() {
            let mut read = [T::zero(); 8];
            for (lane, row) in read.iter_mut().zip(rows.chunks_exact(stride)) {
                let values = row.get(8 * part..).unwrap_or_default();
                *lane = match values.first_chunk::<8>() {
                    Some(values) => T::new(*values),
                    None => T::new(array::from_fn(|at| values.get(at).copied().unwrap_or(0))),
                };
            }
            lanes.copy_from_slice(&T::turned(read)[..lanes.len()]);
        }
        if self.is_oblong() {
            for lane in &mut lanes[..stride] {
                *lane = lane.mix::<12>(2896, T::zero(), 0);
            }
        }
        let range = i32::from(self.depth) + 8;
        inverse(lanes, self.transform.across, kernel, range);
        if kernel == Kernel::Flipped {
            lanes[..width].reverse();
        }
        let (shift, limit) = (self.row_shift(), self.between());
        let parts = lanes[..width].chunks(8).zip(&mut room.middle);
        for (lanes, out) in parts {
            let lane = |at: usize| {
                lanes
                    .get(at)
                    .map_or(T::zero(), |lane| lane.round(shift, limit))
            };
            out[top..top + 8].copy_from_slice(&T::turned(array::from_fn(lane)));
        }
    }

    /// Transforms 8 columns of the `used` rows there are, and adds them.
    fn down<S: Sample, T: Lane>(
        self,
        plane: &mut Canvas<'_, S>,
        kernel: Kernel,
        part: usize,
        used: usize,
        room: &mut Room<T>,
    ) {
        let (width, height) = (self.transform.width(), self.transform.height());
        let lanes = &mut room.lanes;
        lanes[..used].copy_from_slice(&room.middle[part][..used]);
        lanes[used..height].fill(T::zero());
        let range = (i32::from(self.depth) + 6).max(16);
        inverse(lanes, self.transform.down, kernel, range);
        if kernel == Kernel::Flipped {
            lanes[..height].reverse();
        }
        let most = self.most();
        for (at, lane) in lanes[..height].iter().enumerate() {
            let row = plane.row_mut(self.x + 8 * part, self.y + at, width.min(8));
            by_eight(row, |row| {
                let mut samples = S::widened(row);
                lane.add_to::<4>(&mut samples, most);
                S::store(Short::load(&samples), row);
            });
        }
    }
}

/// [`add`] for a DCT with only its first coefficient: all samples change alike.
pub(super) fn add_flat<S: Sample>(plane: &mut Canvas<'_, S>, target: Target, coefficient: i32) {
    let limit = target.between();
    let mut value = coefficient;
    if target.is_oblong() {
        value = scale(value, 2896);
    }
    value = round(scale(value, 2896), target.row_shift()).clamp(-limit, limit - 1);
    let value = round(scale(value, 2896), 4);
    for row in 0..target.transform.height() {
        for out in plane.row_mut(target.x, target.y + row, target.transform.width()) {
            *out = S::of((out.value() + value).clamp(0, target.most().into()));
        }
    }
}

/// [`add`] for 4 by 4 samples coded without loss, a Walsh-Hadamard transform.
pub(super) fn add_lossless<S: Sample>(
    plane: &mut Canvas<'_, S>,
    target: Target,
    coefficients: &[i32],
) {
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
            let sum = out.value().wrapping_add(value);
            *out = S::of(sum.clamp(0, target.most().into()));
        }
    }
}

fn hadamard([a, c, d, b]: [i32; 4]) -> [i32; 4] {
    let (a, d) = (a.wrapping_add(c), d.wrapping_sub(b));
    let half = a.wrapping_sub(d) >> 1;
    let (b, c) = (half.wrapping_sub(b), half.wrapping_sub(c));
    [a.wrapping_sub(b), b, c, d.wrapping_add(c)]
}

/// `value` times a factor of 4096ths.
#[inline(always)]
fn scale(value: i32, factor: i32) -> i32 {
    round(value.wrapping_mul(factor), 12)
}

/// One direction of 8 rows or columns, `size` a power of two over 4, clamped to `range` bits.
fn inverse<T: Lane>(lanes: &mut [T; 64], size: u8, kernel: Kernel, range: i32) {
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
        (Kernel::Identity, _) => steps.identity(size),
        (_, 0) => steps.adst_4(),
        (_, 1) => steps.adst_8(),
        _ => steps.adst_16(),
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
struct Steps<'a, T> {
    lanes: &'a mut [T; 64],
    most: i32,
}

impl<T: Lane> Steps<'_, T> {
    /// Turns two values by an angle.
    #[inline(always)]
    fn turn(&mut self, a: usize, b: usize, angle: i32) {
        let (cosine, sine) = (cosine(angle), cosine(angle - 64));
        let (first, second) = (self.lanes[a], self.lanes[b]);
        self.lanes[a] = first.mix::<12>(cosine, second, -sine);
        self.lanes[b] = first.mix::<12>(sine, second, cosine);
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
        self.lanes[a] = first.sum(second, self.most);
        self.lanes[b] = first.difference(second, self.most);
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
                *lane = T::zero().difference(*lane, self.most);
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

    fn identity(&mut self, size: u8) {
        // sums are not clamped here
        let most = i32::MAX / 2;
        for lane in &mut self.lanes[..4 << size] {
            let more = |by| lane.mix::<12>(by, T::zero(), 0);
            let double = lane.sum(*lane, most);
            *lane = match size {
                // times the root of 2, and twice that, with the whole part apart to stay in range
                0 => lane.sum(more(1697), most),
                1 => double,
                2 => double.sum(more(3394), most),
                _ => double.sum(double, most),
            };
        }
    }

    fn adst_4(&mut self) {
        const SINES: [i32; 4] = [1321, 2482, 3344, 3803];
        let [first, second, third, fourth] = SINES;
        let [a, b, c, d, ..] = *self.lanes;
        let of = |by| T::mix_4::<12>([a, b, c, d], by);
        self.lanes[0] = of([first, third, fourth, second]);
        self.lanes[1] = of([second, third, -first, -fourth]);
        self.lanes[2] = of([third, 0, -third, third]);
        self.lanes[3] = of([first + second, -third, fourth - first, second - fourth]);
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
