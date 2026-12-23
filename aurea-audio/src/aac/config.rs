//! The `AudioSpecificConfig` a file has once for all packets.

use super::bands::RATES;
use crate::Error;
use crate::bits::Bits;

#[derive(Clone, Copy, Debug)]
pub(super) struct Config {
    /// The number of the sample rate, which the bands go by.
    pub(super) bands: usize,
    /// Samples in a second.
    pub(super) rate: u32,
    pub(super) channels: u8,
}

/// The number of the rate whose bands `rate` uses, and the rate itself.
fn read_rate(bits: &mut Bits<'_>) -> Result<(usize, u32), Error> {
    let index = bits.index(4);
    if index != 15 {
        let rate = *RATES.get(index).ok_or(Error::Damaged)?;
        return Ok((index, rate));
    }
    let rate = bits.take(24);
    if rate == 0 {
        return Err(Error::Damaged);
    }
    // one of its own uses the bands of the nearest
    let above = RATES.windows(2).filter(|pair| {
        let (high, low) = (u64::from(pair[0]), u64::from(pair[1]));
        u64::from(rate).pow(2) < high * low
    });
    Ok((above.count(), rate))
}

fn read_kind(bits: &mut Bits<'_>) -> u8 {
    match bits.byte(5) {
        31 => 32 + bits.byte(6),
        kind => kind,
    }
}

impl Config {
    pub(super) fn read(data: &[u8]) -> Result<Self, Error> {
        /// The kinds of AAC. The high bands of HE-AAC are left out, and its base is `LOW`.
        const LOW: u8 = 2;
        const HIGH: [u8; 2] = [5, 29];
        let bits = &mut Bits::new(data);
        let mut kind = read_kind(bits);
        let (bands, rate) = read_rate(bits)?;
        let layout = bits.byte(4);
        if HIGH.contains(&kind) {
            read_rate(bits)?;
            kind = read_kind(bits);
        }
        let short_frames = bits.flag();
        bits.check()?;
        let channels = match layout {
            1..=6 => layout,
            7 => 8,
            _ => return Err(Error::Unsupported),
        };
        if kind != LOW || short_frames {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            bands,
            rate,
            channels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_of_its_own_uses_the_bands_of_the_nearest() {
        for (rate, index) in [(44_100, 4), (50_000, 3), (95_000, 0), (7_000, 12)] {
            let bits = (2_u64 << 59) | (15 << 55) | (rate << 31) | (2 << 27);
            let config = Config::read(&bits.to_be_bytes()).expect("a config");
            assert_eq!(u64::from(config.rate), rate);
            assert_eq!((config.bands, config.channels), (index, 2));
        }
    }
}
