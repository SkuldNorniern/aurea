//! From the samples of a file to the frames that are mixed.

use std::f32::consts::FRAC_1_SQRT_2 as PART;
use std::ops::RangeInclusive;

use super::rate::Resampler;
use super::{Error, Frame, RATE};

/// The rates taken.
const RATES: RangeInclusive<u32> = 1000..=768_000;

pub(super) struct Converter {
    /// How much of each channel goes left and right.
    shares: Vec<Frame>,
    /// None when the rate is the right one.
    resampler: Option<Resampler>,
    frames: Vec<Frame>,
}

/// How much of a channel goes left and right. They are front left, front right, centre, low, back
/// left, back right, side left and side right. Four have no centre and no low one, five no low one,
/// and seven one behind before the sides.
fn share(channel: usize, channels: usize) -> Frame {
    const LEFT: Frame = [PART, 0.0];
    const RIGHT: Frame = [0.0, PART];
    match (channel, channels) {
        (0, _) => [1.0, 0.0],
        (1, _) => [0.0, 1.0],
        (2, 4) | (3, 5) | (5, 7) => LEFT,
        (3, 4) | (4, 5) | (6, 7) => RIGHT,
        (2, _) => [PART; 2],
        // the low one would only shake a small speaker
        (3, _) => [0.0; 2],
        (4, 7) => [PART / 2.0; 2],
        _ if channel.is_multiple_of(2) => LEFT,
        _ => RIGHT,
    }
}

impl Converter {
    pub(super) fn new(rate: u32, channels: u8) -> Result<Self, Error> {
        if !RATES.contains(&rate) || !(1..=8).contains(&channels) {
            return Err(Error::Unsupported);
        }
        let channels = usize::from(channels);
        Ok(Self {
            shares: (0..channels).map(|at| share(at, channels)).collect(),
            resampler: (rate != RATE).then(|| Resampler::new(rate)),
            frames: Vec::new(),
        })
    }

    /// For AAC, where four channels are left, right, centre and behind.
    pub(super) fn with_centre(mut self) -> Self {
        if let [_, _, centre, behind] = &mut self.shares[..] {
            (*centre, *behind) = ([PART; 2], [PART / 2.0; 2]);
        }
        self
    }

    /// Forgets the samples before.
    pub(super) fn reset(&mut self) {
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
    }

    /// Adds `samples`, one of each channel in turn, to `out`.
    pub(super) fn push(&mut self, samples: &[f32], out: &mut Vec<Frame>) {
        let Some(resampler) = &mut self.resampler else {
            mix_down(samples, &self.shares, out);
            return;
        };
        self.frames.clear();
        mix_down(samples, &self.shares, &mut self.frames);
        resampler.push(&self.frames, out);
    }

    /// Gives what is still to come of the samples before.
    pub(super) fn finish(&mut self, out: &mut Vec<Frame>) {
        if let Some(resampler) = &mut self.resampler {
            resampler.finish(out);
        }
    }
}

fn mix_down(samples: &[f32], shares: &[Frame], out: &mut Vec<Frame>) {
    match shares.len() {
        1 => out.extend(samples.iter().map(|x| [*x; 2])),
        2 => out.extend_from_slice(samples.as_chunks().0),
        channels => {
            // all at their loudest are not too loud
            let scale = 1.0 / shares.iter().map(|share| share[0]).sum::<f32>();
            out.extend(samples.chunks_exact(channels).map(|samples| {
                let mut frame = [0.0; 2];
                for (x, share) in samples.iter().zip(shares) {
                    frame[0] += x * share[0] * scale;
                    frame[1] += x * share[1] * scale;
                }
                frame
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_mix_down_as_loud_on_both_sides() {
        for channels in 1..=8 {
            let mut converter = Converter::new(RATE, channels).expect("taken");
            let mut out = Vec::new();
            converter.push(&vec![1.0; channels.into()], &mut out);
            assert_eq!(out.len(), 1);
            assert!(out[0].iter().all(|x| (x - 1.0).abs() < 1e-6), "{channels}");
        }
    }
}
