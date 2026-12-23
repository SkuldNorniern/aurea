//! What the channels of a pair take from each other, and the noise that stands in for some bands.

use aurea_math::sqrt;

use super::bands::Bands;
use super::channel::{Band, Channel, Layout, MAX_BANDS};
use crate::Error;
use crate::bits::Bits;

/// What a pair says of both channels.
pub(super) struct Shared {
    pub(super) layout: Layout,
    /// Whether each band is the middle and the side, not left and right.
    middle: [bool; MAX_BANDS],
    /// Whether that was told band by band.
    single: bool,
}

impl Shared {
    pub(super) fn read(bits: &mut Bits<'_>, bands: &Bands) -> Result<Self, Error> {
        let layout = Layout::read(bits, bands)?;
        let mut out = Self {
            layout,
            middle: [false; MAX_BANDS],
            single: false,
        };
        match bits.take(2) {
            0 => {}
            1 => {
                out.single = true;
                let middle = &mut out.middle[..layout.count()];
                middle.fill_with(|| bits.flag());
            }
            2 => out.middle = [true; MAX_BANDS],
            _ => return Err(Error::Damaged),
        }
        Ok(out)
    }

    /// Turns the pair into left and right.
    pub(super) fn join(&self, pair: &mut [Channel; 2], bands: &Bands) -> Result<(), Error> {
        let [left, right] = pair;
        self.layout.each_part(bands, |band, from, to| {
            let middle = self.middle[band];
            let parts = left.spectrum[from..to]
                .iter_mut()
                .zip(&mut right.spectrum[from..to]);
            match (left.bands[band], right.bands[band]) {
                (_, Band::Copied(factor)) => {
                    let factor = if middle && self.single {
                        -factor
                    } else {
                        factor
                    };
                    parts.for_each(|(left, right)| *right = *left * factor);
                }
                // both the same noise
                (Band::Noise(from), Band::Noise(to)) if middle => {
                    parts.for_each(|(left, right)| *right = *left * (to / from));
                }
                (Band::Noise(_), _) | (_, Band::Noise(_)) => {}
                _ if middle => {
                    parts.for_each(|(left, right)| {
                        (*left, *right) = (*left + *right, *left - *right);
                    });
                }
                _ => {}
            }
            Ok(())
        })
    }
}

/// Where the noise is taken from.
pub(super) struct Noise(u32);

impl Noise {
    pub(super) const fn new() -> Self {
        Self(1)
    }

    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [.., low, high] = self.0.to_le_bytes();
        f32::from(i16::from_le_bytes([low, high]))
    }

    /// Fills the bands of `channel` that are noise.
    pub(super) fn fill(&mut self, channel: &mut Channel, bands: &Bands) -> Result<(), Error> {
        let Channel {
            layout,
            bands: held,
            spectrum,
            ..
        } = channel;
        layout.each_part(bands, |band, from, to| {
            if let Band::Noise(loudness) = held[band] {
                let part = &mut spectrum[from..to];
                part.fill_with(|| self.next());
                let power: f32 = part.iter().map(|x| x * x).sum();
                let factor = loudness / sqrt(power.max(1.0));
                part.iter_mut().for_each(|x| *x *= factor);
            }
            Ok(())
        })
    }
}
