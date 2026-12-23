//! The inverse transform of the codecs: `half` amplitudes to samples that overlap with those of the
//! blocks around, through a complex Fourier transform of half as many points.

use alloc::vec;
use alloc::vec::Vec;
use core::array::from_fn;
use core::f64::consts::PI;

use aurea_math::double::{cos, sin};

type Complex = [f32; 2];

fn mul([a, b]: Complex, [c, d]: Complex) -> Complex {
    [a * c - b * d, a * d + b * c]
}

fn add([a, b]: Complex, [c, d]: Complex) -> Complex {
    [a + c, b + d]
}

fn sub([a, b]: Complex, [c, d]: Complex) -> Complex {
    [a - c, b - d]
}

/// `exp(-i * angle)`.
fn turn(angle: f64) -> Complex {
    #[allow(clippy::cast_possible_truncation)]
    let narrow = |x: f64| x as f32;
    [narrow(cos(angle)), narrow(-sin(angle))]
}

#[allow(clippy::cast_precision_loss)]
fn part(count: usize, of: usize) -> f64 {
    count as f64 / of as f64
}

/// One step of the transform: `radix` parts become one.
struct Pass {
    radix: usize,
    /// For each group, the turns of its parts after the first.
    turns: Vec<Complex>,
}

/// A Fourier transform of a length made of twos, threes and fives.
struct Fourier {
    passes: Vec<Pass>,
    spare: Vec<Complex>,
}

impl Fourier {
    fn new(len: usize) -> Self {
        let mut passes = Vec::new();
        let mut left = len;
        while left > 1 {
            let radix = [4, 2, 3, 5].into_iter().find(|r| left.is_multiple_of(*r));
            let radix = radix.unwrap_or(left);
            let groups = left / radix;
            let turns = (0..groups)
                .flat_map(|group| (1..radix).map(move |k| turn(2.0 * PI * part(group * k, left))))
                .collect();
            passes.push(Pass { radix, turns });
            left = groups;
        }
        Self {
            passes,
            spare: vec![[0.0; 2]; len],
        }
    }

    fn run(&mut self, data: &mut [Complex]) {
        let mut stride = 1;
        for pass in &self.passes {
            match pass.radix {
                2 => step(data, &mut self.spare, stride, &pass.turns, two),
                3 => step(data, &mut self.spare, stride, &pass.turns, three),
                4 => step(data, &mut self.spare, stride, &pass.turns, four),
                _ => step(data, &mut self.spare, stride, &pass.turns, five),
            }
            data.swap_with_slice(&mut self.spare);
            stride *= pass.radix;
        }
    }
}

/// Joins `R` parts of `from` into `to`, `stride` transforms side by side.
#[inline(always)]
fn step<const R: usize>(
    from: &[Complex],
    to: &mut [Complex],
    stride: usize,
    turns: &[Complex],
    join: impl Fn([Complex; R]) -> [Complex; R],
) {
    let span = from.len() / R;
    let mut turns = turns.chunks_exact(R - 1);
    for (group, to) in to.chunks_exact_mut(R * stride).enumerate() {
        let turns = turns.next().unwrap_or(&[]);
        let parts: [&[Complex]; R] = from_fn(|k| &from[span * k + group * stride..][..stride]);
        for at in 0..stride {
            let joined = join(from_fn(|k| parts[k][at]));
            to[at] = joined[0];
            for k in 1..R {
                to[stride * k + at] = mul(joined[k], turns[k - 1]);
            }
        }
    }
}

#[inline(always)]
fn two([a, b]: [Complex; 2]) -> [Complex; 2] {
    [add(a, b), sub(a, b)]
}

#[inline(always)]
fn three([a, b, c]: [Complex; 3]) -> [Complex; 3] {
    const SIN: f32 = 0.866_025_4;
    let sum = add(b, c);
    let [x, y] = sub(b, c);
    let side = [y * SIN, -x * SIN];
    let middle = [a[0] - 0.5 * sum[0], a[1] - 0.5 * sum[1]];
    [add(a, sum), add(middle, side), sub(middle, side)]
}

#[inline(always)]
fn four([a, b, c, d]: [Complex; 4]) -> [Complex; 4] {
    let (even, odd) = (add(a, c), add(b, d));
    let (left, [x, y]) = (sub(a, c), sub(b, d));
    let side = [y, -x];
    [
        add(even, odd),
        add(left, side),
        sub(even, odd),
        sub(left, side),
    ]
}

#[inline(always)]
fn five([a, b, c, d, e]: [Complex; 5]) -> [Complex; 5] {
    const COS: [f32; 2] = [0.309_017, -0.809_017];
    const SIN: [f32; 2] = [0.951_056_5, 0.587_785_25];
    let (near, far) = (add(b, e), add(c, d));
    let (near_side, far_side) = (sub(b, e), sub(c, d));
    let middle = |x: f32, y: f32| from_fn(|i| a[i] + near[i] * x + far[i] * y);
    let side = |x: f32, y: f32| {
        let [re, im]: Complex = from_fn(|i| near_side[i] * x + far_side[i] * y);
        [im, -re]
    };
    let (first, second) = (middle(COS[0], COS[1]), middle(COS[1], COS[0]));
    let (first_side, second_side) = (side(SIN[0], SIN[1]), side(SIN[1], -SIN[0]));
    [
        add(a, add(near, far)),
        add(first, first_side),
        add(second, second_side),
        sub(second, second_side),
        sub(first, first_side),
    ]
}

/// The transform of blocks of `half` amplitudes, an even number.
pub(crate) struct Mdct {
    fourier: Fourier,
    turns: Vec<Complex>,
    data: Vec<Complex>,
}

impl Mdct {
    pub(crate) fn new(half: usize) -> Self {
        Self {
            fourier: Fourier::new(half / 2),
            turns: (0..half / 2)
                .map(|k| turn(PI * part(8 * k + 1, 8 * half)))
                .collect(),
            data: vec![[0.0; 2]; half / 2],
        }
    }

    /// Turns amplitudes into `sum over k of amplitude[k] * cos(pi / half * (n + 1/2) * (k + 1/2))`
    /// for each `n` below `half`, times `scale`.
    ///
    /// The samples of the block are these folded out: from the middle to the end, that mirrored and
    /// negated, and then the start, mirrored and negated, and negated.
    pub(crate) fn run(&mut self, amplitudes: &mut [f32], scale: f32) {
        let half = amplitudes.len();
        for (k, (data, turn)) in self.data.iter_mut().zip(&self.turns).enumerate() {
            let pair = [amplitudes[2 * k], amplitudes[half - 1 - 2 * k]];
            *data = mul(pair, *turn);
        }
        self.fourier.run(&mut self.data);
        for (k, (data, turn)) in self.data.iter().zip(&self.turns).enumerate() {
            let [re, im] = mul(*data, *turn);
            amplitudes[2 * k] = re * scale;
            amplitudes[half - 1 - 2 * k] = -im * scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_sum_it_stands_for() {
        // the lengths of AAC and of Opus
        for half in [128, 1024, 120, 240, 480, 960] {
            let mut seed = 1_u32;
            let input: Vec<f32> = (0..half)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    f32::from((seed >> 16).to_le_bytes()[0]) / 128.0 - 1.0
                })
                .collect();
            let mut output = input.clone();
            Mdct::new(half).run(&mut output, 0.5);
            for (n, got) in output.iter().enumerate() {
                let term = |(k, x): (usize, &f32)| {
                    let angle = PI * part((2 * n + 1) * (2 * k + 1), 4 * half);
                    f64::from(*x) * cos(angle)
                };
                let want: f64 = input.iter().enumerate().map(term).sum();
                let off = f64::from(*got) - want * 0.5;
                assert!(off.abs() < 1e-4, "{half} at {n}: off by {off}");
            }
        }
    }
}
