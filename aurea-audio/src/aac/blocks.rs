//! From the spectrum of a channel to its samples: each block fades into the next.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::PI;

use aurea_math::double::{sin, sqrt};

use super::channel::{Blocks, FRAME, Layout, SHORT};
use crate::mdct::Mdct;

/// Where in a block of long size the short ones start.
const EDGE: usize = (FRAME - SHORT) / 2;

/// How a block fades in, for each of the two shapes. It fades out the same way backwards.
struct Fades([Vec<f32>; 2]);

impl Fades {
    /// `sharpness` is the one of the second shape.
    fn new(len: usize, sharpness: f64) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let part = |at: usize| at as f64 / len as f64;
        #[allow(clippy::cast_possible_truncation)]
        let narrow = |x: f64| x as f32;
        let sine = (0..len).map(|at| narrow(sin(PI / 2.0 * (part(2 * at + 1) / 2.0))));
        // a Kaiser window summed up
        let kaiser: Vec<f64> = (0..=len)
            .map(|at| {
                let off = 2.0 * part(at) - 1.0;
                bessel(PI * sharpness * sqrt((1.0 - off * off).max(0.0)))
            })
            .collect();
        let whole: f64 = kaiser.iter().sum();
        let mut sum = 0.0;
        let derived = kaiser[..len].iter().map(|value| {
            sum += value;
            narrow(sqrt(sum / whole))
        });
        Self([sine.collect(), derived.collect()])
    }
}

/// The modified Bessel function of order 0.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term, mut n) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        let step = x / (2.0 * n);
        term *= step * step;
        sum += term;
        n += 1.0;
    }
    sum
}

/// What a channel keeps from one packet to the next.
pub(super) struct Tail {
    /// The end of the last block, faded out.
    rest: [f32; FRAME],
    /// The shape of its window.
    shape: usize,
}

impl Tail {
    pub(super) const fn new() -> Self {
        Self {
            rest: [0.0; FRAME],
            shape: 0,
        }
    }
}

pub(super) struct Synthesis {
    long: Mdct,
    short: Mdct,
    long_fades: Fades,
    short_fades: Fades,
    /// The blocks of a packet, over twice its length.
    whole: Box<[f32]>,
}

impl Synthesis {
    pub(super) fn new() -> Self {
        Self {
            long: Mdct::new(FRAME),
            short: Mdct::new(SHORT),
            long_fades: Fades::new(FRAME, 4.0),
            short_fades: Fades::new(SHORT, 6.0),
            whole: vec![0.0; 2 * FRAME].into(),
        }
    }

    /// The samples of a packet, left in [`samples`](Self::samples). Uses up the spectrum.
    pub(super) fn run(&mut self, layout: &Layout, spectrum: &mut [f32; FRAME], tail: &mut Tail) {
        /// Amplitudes are for samples of 16 bits, and twice over the length of a block.
        const LOUDNESS: f32 = 1.0 / 32768.0;
        #[allow(clippy::cast_precision_loss)]
        const SCALES: [f32; 2] = [LOUDNESS / FRAME as f32, LOUDNESS / SHORT as f32];
        let (before, shape) = (tail.shape, layout.shape);
        self.whole.fill(0.0);
        if layout.is_short() {
            let fades = &self.short_fades.0;
            for (at, block) in spectrum.as_chunks_mut::<SHORT>().0.iter_mut().enumerate() {
                self.short.run(block, SCALES[1]);
                let place = &mut self.whole[EDGE + at * SHORT..][..2 * SHORT];
                let fade_in = &fades[if at == 0 { before } else { shape }];
                lay(block, place, fade_in, &fades[shape]);
            }
        } else {
            self.long.run(spectrum, SCALES[0]);
            let fades = [&self.long_fades.0, &self.short_fades.0];
            let after_short = layout.blocks == Blocks::Stop;
            let before_short = layout.blocks == Blocks::Start;
            lay(
                spectrum,
                &mut self.whole,
                &fades[usize::from(after_short)][before],
                &fades[usize::from(before_short)][shape],
            );
        }
        let (now, later) = self.whole.split_at_mut(FRAME);
        for (sample, rest) in now.iter_mut().zip(&tail.rest) {
            *sample += rest;
        }
        tail.rest.copy_from_slice(later);
        tail.shape = shape;
    }

    pub(super) fn samples(&self) -> &[f32] {
        &self.whole[..FRAME]
    }
}

/// Adds a transformed block to `place`, twice as long, folded out and faded in and out. A fade
/// shorter than half of it is in the middle of that half.
fn lay(block: &[f32], place: &mut [f32], fade_in: &[f32], fade_out: &[f32]) {
    let (start, end) = block.split_at(block.len() / 2);
    let (first, second) = place.split_at_mut(block.len());
    let edge = (block.len() - fade_in.len()) / 2;
    // the parts at full loudness, after the fade in and before the fade out
    let folded = end.iter().copied().chain(end.iter().rev().map(|x| -x));
    for (at, (out, x)) in first.iter_mut().zip(folded).enumerate().skip(edge) {
        *out += x * fade_in.get(at - edge).unwrap_or(&1.0);
    }
    let edge = (block.len() - fade_out.len()) / 2;
    let folded = start.iter().rev().chain(start).map(|x| -x);
    for (at, (out, x)) in second
        .iter_mut()
        .zip(folded)
        .enumerate()
        .take(edge + fade_out.len())
    {
        let from_end = edge + fade_out.len() - 1 - at;
        *out += x * fade_out.get(from_end).unwrap_or(&1.0);
    }
}
