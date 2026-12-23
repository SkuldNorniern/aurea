//! From amplitudes to the samples of 32 bands.

use core::array::from_fn;
use core::f64::consts::PI;

use aurea_math::double::{cos, sin, sqrt};

use super::HALF;
use super::header::{Granule, Window};

/// The bands, and the samples of each in a granule.
pub(super) const BANDS: usize = 32;
pub(super) const TIMES: usize = 18;

/// What a channel keeps from one granule to the next.
pub(super) type Tail = [[f32; TIMES]; BANDS];

pub(super) struct Hybrid {
    long: Waves<18>,
    short: Waves<6>,
    /// For long, start and stop blocks.
    windows: [[f32; 2 * TIMES]; 3],
    short_window: [f32; 12],
    /// How much of each other two bands take back near their edge.
    leaks: [(f32, f32); 8],
}

#[allow(clippy::cast_possible_truncation)]
fn narrow(x: f64) -> f32 {
    x as f32
}

/// The cosines of a transform this short, which is faster without a Fourier transform.
struct Waves<const N: usize>([[f32; N]; N]);

impl<const N: usize> Waves<N> {
    fn new() -> Self {
        #[allow(clippy::cast_precision_loss)]
        let angle = |k: usize, n: usize| ((2 * n + 1) * (2 * k + 1)) as f64 / (4 * N) as f64;
        Self(from_fn(|k| from_fn(|n| narrow(cos(PI * angle(k, n))))))
    }

    /// `sum over k of amplitude[k] * cos(pi / N * (n + 1/2) * (k + 1/2))` for each `n`.
    #[inline(always)]
    fn run(&self, amplitudes: &[f32; N]) -> [f32; N] {
        let mut out = [0.0; N];
        for (amplitude, wave) in amplitudes.iter().zip(&self.0) {
            for (out, wave) in out.iter_mut().zip(wave) {
                *out += amplitude * wave;
            }
        }
        out
    }
}

impl Hybrid {
    pub(super) fn new() -> Self {
        #[allow(clippy::cast_precision_loss)]
        let sine = |at: usize, len: usize| narrow(sin(PI * (at as f64 + 0.5) / len as f64));
        let long = from_fn(|at| sine(at, 36));
        let start: [f32; 36] = from_fn(|at| match at {
            0..18 => long[at],
            18..24 => 1.0,
            24..30 => sine(at - 18, 12),
            _ => 0.0,
        });
        let stop = from_fn(|at| start[35 - at]);
        let leaks = [
            -0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037,
        ];
        Self {
            long: Waves::new(),
            short: Waves::new(),
            windows: [long, start, stop],
            short_window: from_fn(|at| sine(at, 12)),
            leaks: leaks.map(|leak| {
                let whole = sqrt(1.0 + leak * leak);
                (narrow(1.0 / whole), narrow(leak / whole))
            }),
        }
    }

    /// Changes `spectrum`, of which `end` amplitudes are not 0, into 18 samples of each band.
    pub(super) fn run(
        &mut self,
        granule: &Granule,
        spectrum: &mut [f32; HALF],
        end: usize,
        tail: &mut Tail,
    ) {
        let mixed = if granule.is_mixed { 2 } else { 0 };
        let (long, window) = match granule.window {
            Window::Long => (BANDS, &self.windows[0]),
            Window::Start => (BANDS, &self.windows[1]),
            Window::Short => (mixed, &self.windows[0]),
            Window::Stop => (BANDS, &self.windows[2]),
        };
        let bands = undo_leaks(&self.leaks, spectrum, end, long);
        for (at, (band, tail)) in spectrum
            .as_chunks_mut::<TIMES>()
            .0
            .iter_mut()
            .zip(tail)
            .enumerate()
        {
            if at >= bands {
                *band = *tail;
                *tail = [0.0; TIMES];
            } else if at < long {
                *band = self.long.run(band);
                let window = if at < mixed { &self.windows[0] } else { window };
                lay_long(band, window, tail);
            } else {
                run_short(&self.short, &self.short_window, band, tail);
            }
            // every other band runs backwards
            if at % 2 == 1 {
                for x in band.iter_mut().skip(1).step_by(2) {
                    *x = -*x;
                }
            }
        }
    }
}

/// Takes back what the bands took of each other, and gives how many have amplitudes then.
fn undo_leaks(
    leaks: &[(f32, f32); 8],
    spectrum: &mut [f32; HALF],
    end: usize,
    long: usize,
) -> usize {
    let bands = (end.div_ceil(TIMES) + 1).min(BANDS);
    for edge in 1..bands.min(long) {
        let (below, above) = spectrum.split_at_mut(edge * TIMES);
        let pairs = below.iter_mut().rev().zip(above);
        for ((below, above), (keep, leak)) in pairs.zip(leaks) {
            (*below, *above) = (*below * keep - *above * leak, *above * keep + *below * leak);
        }
    }
    bands
}

fn run_short(
    waves: &Waves<6>,
    window: &[f32; 12],
    band: &mut [f32; TIMES],
    tail: &mut [f32; TIMES],
) {
    let mut whole = [0.0; 2 * TIMES];
    for block in 0..3 {
        // the amplitudes of the three blocks take turns
        let part: [f32; 6] = from_fn(|at| band[at * 3 + block]);
        let part = waves.run(&part);
        let place = &mut whole[6 + 6 * block..][..12];
        for ((out, x), level) in place.iter_mut().zip(unfold(&part)).zip(window) {
            *out += x * level;
        }
    }
    let (now, later) = whole.split_at(TIMES);
    for ((out, x), before) in band.iter_mut().zip(now).zip(&*tail) {
        *out = x + before;
    }
    tail.copy_from_slice(later);
}

fn lay_long(band: &mut [f32; TIMES], window: &[f32; 2 * TIMES], tail: &mut [f32; TIMES]) {
    let block = *band;
    let mut whole = unfold(&block).zip(window).map(|(x, level)| x * level);
    for (out, before) in band.iter_mut().zip(&*tail) {
        *out = whole.next().unwrap_or(0.0) + before;
    }
    for (out, x) in tail.iter_mut().zip(whole) {
        *out = x;
    }
}

/// The samples of a block from what the transform leaves of them.
fn unfold(block: &[f32]) -> impl Iterator<Item = f32> {
    let (start, end) = block.split_at(block.len() / 2);
    let first = end.iter().copied().chain(end.iter().rev().map(|x| -x));
    first.chain(start.iter().rev().chain(start).map(|x| -x))
}
