//! HDR to the light a usual screen has.
//!
//! White of 203 nits and more is brought together as BT.2390 does, for video of up to 1,000 nits.
//! What is darker keeps its light.

use alloc::vec::Vec;

use mantissa::{exp, powf, sqrt};

use crate::common::picture::filled;
use crate::{Error, YuvTransfer};

/// Entries of a table.
const STEPS: usize = 1 << 12;
/// White in SDR, where 1 is the 1,000 nits HDR is taken to go up to.
const WHITE: f32 = 0.203;
/// The parts of red, green and blue in the light of BT.2020.
const LUMA: [f32; 3] = [0.2627, 0.678, 0.0593];

/// Red, green and blue of BT.709 from those of a wider standard.
type Primaries = [[f32; 3]; 3];
const BT2020: Primaries = [
    [1.6605, -0.5876, -0.0728],
    [-0.1246, 1.1329, -0.0083],
    [-0.0182, -0.1006, 1.1187],
];
const P3: Primaries = [
    [1.2249, -0.2247, 0.0],
    [-0.042, 1.0419, 0.0],
    [-0.0197, -0.0786, 1.0979],
];
const BT709: Primaries = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The light of a PQ signal, where 1 is 1,000 nits.
fn from_pq(signal: f32) -> f32 {
    let root = powf(signal, 32.0 / 2523.0);
    let light = (root - 0.835_937_5).max(0.0) / (18.851_563 - 18.6875 * root);
    10.0 * powf(light, 8192.0 / 1305.0)
}

fn to_pq(light: f32) -> f32 {
    let root = powf(light / 10.0, 1305.0 / 8192.0);
    powf(
        (0.835_937_5 + 18.851_563 * root) / (1.0 + 18.6875 * root),
        2523.0 / 32.0,
    )
}

/// The light of an HLG signal in front of the camera.
fn from_hlg(signal: f32) -> f32 {
    if signal <= 0.5 {
        signal * signal / 3.0
    } else {
        (exp((signal - 0.559_910_7) / 0.178_832_77) + 0.284_668_92) / 12.0
    }
}

/// What the brightest of red, green and blue becomes, up to [`WHITE`].
fn compressed(light: f32) -> f32 {
    let peak = to_pq(1.0);
    let most = to_pq(WHITE) / peak;
    let knee = 1.5 * most - 0.5;
    let signal = to_pq(light) / peak;
    if signal <= knee {
        return light;
    }
    let t = ((signal - knee) / (1.0 - knee)).min(1.0);
    let (square, cube) = (t * t, t * t * t);
    let signal = (2.0 * cube - 3.0 * square + 1.0) * knee
        + (cube - 2.0 * square + t) * (1.0 - knee)
        + (3.0 * square - 2.0 * cube) * most;
    from_pq(signal * peak).min(WHITE)
}

fn to_srgb(light: f32) -> f32 {
    if light <= 0.003_130_8 {
        12.92 * light
    } else {
        1.055 * powf(light, 1.0 / 2.4) - 0.055
    }
}

/// What a value from 0 to 1 is in `table`.
fn find<T: Copy>(table: &[T], value: f32) -> T {
    table[((value * (STEPS - 1) as f32 + 0.5) as usize).min(STEPS - 1)]
}

/// What a value below 1 is between the two entries it is nearest to.
fn between(table: &[f32], value: f32) -> f32 {
    let place = value * (STEPS - 1) as f32;
    let at = (place as usize).min(STEPS - 2);
    table[at] + (table[at + 1] - table[at]) * (place - at as f32)
}

fn table<T: Copy + Default>(entry: impl Fn(f32) -> T) -> Result<Vec<T>, Error> {
    let mut table = filled(STEPS, T::default())?;
    for (at, out) in table.iter_mut().enumerate() {
        *out = entry(at as f32 / (STEPS - 1) as f32);
    }
    Ok(table)
}

/// Tables from samples to a usual screen.
pub(super) struct Tone {
    /// The light of a signal.
    light: Vec<f32>,
    /// How a screen brightens light in front of the camera, by its root. Only for HLG.
    screen: Option<Vec<f32>>,
    /// What light is multiplied with, by the root of the brightest of three.
    gain: Vec<f32>,
    /// Samples of sRGB, by the root of light.
    shade: Vec<u8>,
    primaries: Primaries,
}

impl Tone {
    /// `None` for video that is not HDR. `primaries` is a code point of ITU-T H.273.
    pub(super) fn new(transfer: YuvTransfer, primaries: u8) -> Result<Option<Self>, Error> {
        let hlg = match transfer {
            YuvTransfer::Sdr => return Ok(None),
            YuvTransfer::Pq => false,
            YuvTransfer::Hlg => true,
        };
        Ok(Some(Self {
            light: table(if hlg { from_hlg } else { from_pq })?,
            screen: hlg
                .then(|| table(|root| powf(root * root, 0.2)))
                .transpose()?,
            gain: table(|root| {
                let light = (root * root).max(1e-6);
                compressed(light) / light / WHITE
            })?,
            shade: table(|root| (to_srgb(root * root) * 255.0 + 0.5) as u8)?,
            primaries: match primaries {
                1 => BT709,
                11 | 12 => P3,
                _ => BT2020,
            },
        }))
    }

    /// The pixel of red, green and blue as the samples have them, from 0 to 1.
    #[inline]
    pub(super) fn pixel(&self, signal: [f32; 3]) -> [u8; 4] {
        let mut light = signal.map(|signal| find(&self.light, signal.max(0.0)));
        let of = |factors: [f32; 3], [r, g, b]: [f32; 3]| {
            factors[0] * r + factors[1] * g + factors[2] * b
        };
        if let Some(screen) = &self.screen {
            let by = find(screen, sqrt(of(LUMA, light)));
            light = light.map(|light| light * by);
        }
        let most = light[0].max(light[1]).max(light[2]);
        let gain = if most < 1.0 {
            between(&self.gain, sqrt(most))
        } else {
            1.0 / most
        };
        let light = light.map(|light| light * gain);
        let [red, green, blue] = self
            .primaries
            .map(|row| find(&self.shade, sqrt(of(row, light).max(0.0))));
        [red, green, blue, 255]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_is_the_light_it_stands_for() {
        // the values BT.2408 gives for white
        assert!((to_pq(WHITE) - 0.58).abs() < 0.001);
        assert!((from_hlg(0.75) - 0.265).abs() < 0.001);
        for signal in [0.0, 0.1, 0.5, 0.75] {
            assert!((to_pq(from_pq(signal)) - signal).abs() < 0.001);
        }
    }

    #[test]
    fn grey_stays_grey_and_brighter_stays_brighter() {
        for transfer in [YuvTransfer::Pq, YuvTransfer::Hlg] {
            let tone = Tone::new(transfer, 9).unwrap().unwrap();
            let grey = |at: u16| tone.pixel([f32::from(at) / 1023.0; 3]);
            let shades: Vec<_> = (0..1024).map(grey).collect();
            assert!(
                shades
                    .iter()
                    .all(|[r, g, b, _]| r.abs_diff(*g) < 2 && g.abs_diff(*b) < 2)
            );
            assert!(shades.is_sorted_by_key(|pixel| pixel[1]));
            assert_eq!((shades[0], shades[1023]), ([0, 0, 0, 255], [255; 4]));
        }
        assert!(Tone::new(YuvTransfer::Sdr, 9).unwrap().is_none());
    }
}
