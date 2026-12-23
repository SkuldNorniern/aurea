//! Goes from any rate to the one sound is mixed at, by a windowed sinc.

use std::f64::consts::PI;

use super::{Frame, RATE};

/// The samples each new one comes from, more when going down.
const TAPS: usize = 64;

/// The places between two samples there are filters for. What lies between is blended.
const PLACES: u16 = 256;

/// How far down the window goes at its ends.
const STEEP: f64 = 9.0;

/// Where the filter cuts off, of half the lower rate.
const EDGE: f64 = 0.95;

pub(super) struct Resampler {
    rate: u32,
    taps: usize,
    /// The filters, one place after the other.
    filters: Vec<f32>,
    /// The samples still needed.
    line: Vec<Frame>,
    /// Where the next sample starts in `line`, and how far after that, in parts of [`RATE`].
    at: usize,
    part: u32,
}

/// The modified Bessel function of order 0, which the window is made of.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        let half = x / (2.0 * f64::from(k));
        term *= half * half;
        sum += term;
    }
    sum
}

fn filters(taps: usize, edge: f64) -> Vec<f32> {
    let half = taps as f64 / 2.0;
    let mut filters = Vec::with_capacity(taps * (usize::from(PLACES) + 1));
    for place in 0..=PLACES {
        let part = f64::from(place) / f64::from(PLACES);
        let filter = (0..taps).map(|tap| {
            let x = tap as f64 + 1.0 - half - part;
            let angle = PI * edge * x;
            let sinc = if angle.abs() < 1e-9 {
                1.0
            } else {
                angle.sin() / angle
            };
            let across = x / half;
            sinc * bessel(STEEP * (1.0 - across * across).max(0.0).sqrt())
        });
        let filter: Vec<f64> = filter.collect();
        let sum: f64 = filter.iter().sum();
        #[allow(clippy::cast_possible_truncation)]
        filters.extend(filter.iter().map(|tap| (tap / sum) as f32));
    }
    filters
}

impl Resampler {
    pub(super) fn new(rate: u32) -> Self {
        let taps = TAPS * rate.div_ceil(RATE) as usize;
        let edge = EDGE * (f64::from(RATE) / f64::from(rate)).min(1.0);
        let mut resampler = Self {
            rate,
            taps,
            filters: filters(taps, edge),
            line: Vec::new(),
            at: 0,
            part: 0,
        };
        resampler.reset();
        resampler
    }

    /// Forgets the samples before.
    pub(super) fn reset(&mut self) {
        self.line.clear();
        self.line.resize(self.taps / 2 - 1, [0.0; 2]);
        (self.at, self.part) = (0, 0);
    }

    pub(super) fn push(&mut self, samples: &[Frame], out: &mut Vec<Frame>) {
        self.line.extend_from_slice(samples);
        while let Some(line) = self.line.get(self.at..self.at + self.taps) {
            out.push(self.sample(line));
            let part = self.part + self.rate;
            self.at += (part / RATE) as usize;
            self.part = part % RATE;
        }
        let used = self.at.min(self.line.len());
        self.line.drain(..used);
        self.at -= used;
    }

    /// Gives what the last samples still are in.
    pub(super) fn finish(&mut self, out: &mut Vec<Frame>) {
        self.push(&vec![[0.0; 2]; self.taps / 2], out);
        self.reset();
    }

    fn sample(&self, line: &[Frame]) -> Frame {
        const STEP: u32 = RATE / 8;
        // 256 places in 48000 parts are 32 in 6000
        let place = self.part * u32::from(PLACES / 8);
        let part = (place % STEP) as f32 / STEP as f32;
        let start = (place / STEP) as usize * self.taps;
        let filters = &self.filters[start..][..2 * self.taps];
        let (first, second) = filters.split_at(self.taps);
        let mut sum = [0.0; 2];
        for ((x, a), b) in line.iter().zip(first).zip(second) {
            let tap = a + (b - a) * part;
            sum[0] += x[0] * tap;
            sum[1] += x[1] * tap;
        }
        sum
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn a_tone_stays_as_it_was_and_in_time() {
        for rate in [8000, 11_025, 44_100, 88_200, 192_000] {
            let len = rate / 4;
            let tone = |at: u32, rate: u32| (f64::from(at) / f64::from(rate) * 1000.0 * TAU).sin();
            let samples: Vec<Frame> = (0..len).map(|at| [tone(at, rate) as f32, 0.0]).collect();
            let (mut resampler, mut out) = (Resampler::new(rate), Vec::new());
            for samples in samples.chunks(777) {
                resampler.push(samples, &mut out);
            }
            resampler.finish(&mut out);
            let want = (u64::from(len) * u64::from(RATE)).div_ceil(rate.into());
            assert_eq!(out.len() as u64, want, "{rate}");
            // the ends are next to nothing at all
            for (at, frame) in (0..).zip(&out).skip(1000).take(out.len() - 2000) {
                let off = f64::from(frame[0]) - tone(at, RATE);
                assert!(off.abs() < 1e-3, "{rate}: off by {off} at {at}");
            }
        }
    }

    #[test]
    fn what_would_come_back_as_another_tone_is_gone() {
        let mut resampler = Resampler::new(96_000);
        let tone = |at: u32| (f64::from(at) / 96_000.0 * 30_000.0 * TAU).sin() as f32;
        let samples: Vec<Frame> = (0..24_000).map(|at| [tone(at); 2]).collect();
        let mut out = Vec::new();
        resampler.push(&samples, &mut out);
        let loudest = out[1000..]
            .iter()
            .flatten()
            .fold(0.0, |a: f32, b| a.max(b.abs()));
        assert!(loudest < 1e-3, "{loudest}");
    }
}
