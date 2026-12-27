//! From packets to the frames that are mixed.

use std::time::Duration;

use aurea_media::Codec;
use aurea_media::pcm::{Format, Layout};

use super::convert::Converter;
use super::feed::frame_at;
use super::{Error, Frame};
use crate::{aac, flac, mp3, opus, vorbis};

/// How long a decoder takes to settle after a jump. Opus needs the longest, for steady tones.
pub(super) const SETTLE: Duration = Duration::from_millis(200);

enum Decoder {
    Aac(Box<aac::Decoder>),
    Opus {
        decoder: Box<opus::Decoder>,
        gain: f32,
    },
    Vorbis(Box<vorbis::Decoder>),
    Mp3(Box<mp3::Decoder>),
    Flac(flac::Decoder),
    Pcm(Format),
}

impl Decoder {
    /// Gives the decoder with the rate and the channels of what it decodes.
    fn new(codec: &Codec) -> Result<(Self, u32, u8), Error> {
        Ok(match codec {
            Codec::Aac(config) => {
                let decoder = Box::new(aac::Decoder::new(config)?);
                let (rate, channels) = (decoder.rate(), decoder.channels());
                (Self::Aac(decoder), rate, channels)
            }
            Codec::Opus { channels, gain, .. } => {
                let decoder = Box::new(opus::Decoder::new(*channels)?);
                let gain = 10_f32.powf(f32::from(*gain) / 256.0 / 20.0);
                (Self::Opus { decoder, gain }, 48_000, *channels)
            }
            Codec::Vorbis { info, setup } => {
                let decoder = Box::new(vorbis::Decoder::new(info, setup)?);
                let (rate, channels) = (decoder.rate(), decoder.channels());
                (Self::Vorbis(decoder), rate, channels)
            }
            Codec::Mp3 { rate, channels } => {
                let decoder = mp3::Decoder::new(*channels)?;
                (Self::Mp3(Box::new(decoder)), *rate, *channels)
            }
            Codec::Flac(info) => {
                let decoder = flac::Decoder::new(info)?;
                let (rate, channels) = (decoder.rate(), decoder.channels());
                (Self::Flac(decoder), rate, channels)
            }
            Codec::Pcm(Layout {
                rate,
                channels,
                format,
                ..
            }) => (Self::Pcm(*format), *rate, *channels),
            _ => return Err(Error::Unsupported),
        })
    }

    fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
        match self {
            Self::Aac(decoder) => decoder.decode(packet, samples)?,
            Self::Vorbis(decoder) => decoder.decode(packet, samples)?,
            Self::Mp3(decoder) => decoder.decode(packet, samples)?,
            Self::Flac(decoder) => decoder.decode(packet, samples)?,
            Self::Opus { decoder, gain } => {
                decoder.decode(packet, samples)?;
                for x in samples {
                    *x *= *gain;
                }
            }
            Self::Pcm(format) => {
                samples.clear();
                return read_pcm(*format, packet, samples);
            }
        }
        Ok(())
    }

    fn reset(&mut self) {
        match self {
            Self::Aac(decoder) => decoder.reset(),
            Self::Vorbis(decoder) => decoder.reset(),
            Self::Mp3(decoder) => decoder.reset(),
            Self::Opus { decoder, .. } => decoder.reset(),
            Self::Flac(_) | Self::Pcm(_) => {}
        }
    }
}

fn read_pcm(format: Format, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
    /// One above the largest number of 32 bits.
    const FULL: f32 = 2_147_483_648.0;
    match format {
        Format::U8 => samples.extend(packet.iter().map(|x| (f32::from(*x) - 128.0) / 128.0)),
        Format::I16 => samples.extend(
            (packet.as_chunks().0.iter()).map(|x| f32::from(i16::from_le_bytes(*x)) / 32768.0),
        ),
        Format::I24 => samples.extend(
            (packet.as_chunks().0.iter())
                .map(|[a, b, c]| i32::from_le_bytes([0, *a, *b, *c]) as f32 / FULL),
        ),
        Format::I32 => samples
            .extend((packet.as_chunks().0.iter()).map(|x| i32::from_le_bytes(*x) as f32 / FULL)),
        Format::F32 => {
            samples.extend((packet.as_chunks().0.iter()).map(|x| f32::from_le_bytes(*x)));
        }
        #[allow(clippy::cast_possible_truncation)]
        Format::F64 => {
            samples.extend((packet.as_chunks().0.iter()).map(|x| f64::from_le_bytes(*x) as f32));
        }
        _ => return Err(Error::Unsupported),
    }
    // a file can hold floats that are no number
    for x in samples {
        if !x.is_finite() {
            *x = 0.0;
        }
    }
    Ok(())
}

/// Turns the packets of a track into frames.
pub(super) struct Decoding {
    decoder: Decoder,
    converter: Converter,
    rate: u32,
    channels: usize,
    samples: Vec<f32>,
    /// Where the next packet starts, in samples of each channel. None after a jump.
    at: Option<u64>,
    /// What comes before this is not played.
    from: u64,
    /// Nor what comes after this.
    end: u64,
    /// Whether a packet decoded so far.
    any: bool,
}

impl Decoding {
    /// For a track of `codec` that ends at `end`.
    pub(super) fn new(codec: &Codec, end: Option<Duration>) -> Result<Self, Error> {
        let (decoder, rate, channels) = Decoder::new(codec)?;
        let mut converter = Converter::new(rate, channels)?;
        if matches!(decoder, Decoder::Aac(_)) {
            converter = converter.with_centre();
        }
        Ok(Self {
            decoder,
            converter,
            rate,
            channels: channels.into(),
            samples: Vec::new(),
            at: Some(0),
            from: 0,
            end: end.map_or(u64::MAX, |end| frame_at(end, rate)),
            any: false,
        })
    }

    pub(super) fn converter(&mut self) -> &mut Converter {
        &mut self.converter
    }

    /// Whether a packet decoded so far.
    pub(super) fn has_any(&self) -> bool {
        self.any
    }

    pub(super) fn is_over(&self) -> bool {
        self.at.is_some_and(|at| at >= self.end)
    }

    /// Where it is. What is before is not played.
    pub(super) fn time(&self) -> Duration {
        let at = self.at.unwrap_or(self.from).max(self.from);
        Duration::from_nanos(at.saturating_mul(1_000_000_000) / u64::from(self.rate))
    }

    /// Adds the frames of `packet` to `out`. It shows at `time`, and `early` of its
    /// start and `late` of its end are not played.
    pub(super) fn decode(
        &mut self,
        packet: &[u8],
        time: Duration,
        early: Duration,
        late: Duration,
        out: &mut Vec<Frame>,
    ) -> Result<(), Error> {
        let len = self.samples.len();
        match self.decoder.decode(packet, &mut self.samples) {
            Ok(()) => self.any = true,
            Err(Error::Unsupported) if !self.any => return Err(Error::Unsupported),
            // silence for as long, so that the rest stays in time
            Err(_) => self.samples.resize(len, 0.0),
        }
        let early = usize::try_from(frame_at(early, self.rate)).unwrap_or(usize::MAX);
        let late = usize::try_from(frame_at(late, self.rate)).unwrap_or(usize::MAX);
        let len = self.samples.len();
        let heard = len.saturating_sub(late.saturating_mul(self.channels));
        let samples = skip(&self.samples[..heard], early, self.channels);
        let count = (samples.len() / self.channels) as u64;
        let start = self.at.unwrap_or_else(|| frame_at(time, self.rate));
        // the first packet of some codecs only prepares the next, which tells the time then
        self.at = (count > 0 || self.at.is_some()).then_some(start + count);
        let before = usize::try_from(self.from.saturating_sub(start)).unwrap_or(usize::MAX);
        let kept = usize::try_from(self.end.saturating_sub(start)).unwrap_or(usize::MAX);
        let samples = &samples[..samples.len().min(kept.saturating_mul(self.channels))];
        self.converter
            .push(skip(samples, before, self.channels), out);
        Ok(())
    }

    /// Takes the time from the next packet, and plays what comes from `time` on.
    pub(super) fn go(&mut self, time: Duration) {
        self.at = None;
        self.from = frame_at(time, self.rate);
    }

    /// Forgets the packets before.
    pub(super) fn reset(&mut self) {
        self.decoder.reset();
    }
}

/// Leaves out the first `count` samples of each channel.
fn skip(samples: &[f32], count: usize, channels: usize) -> &[f32] {
    samples.get(count.saturating_mul(channels)..).unwrap_or(&[])
}
