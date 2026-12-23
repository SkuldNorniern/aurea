//! The sound of a file, decoded as it plays.

use std::fs::File as OsFile;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aurea_media::pcm::{Format, Layout};
use aurea_media::{Codec, Error as MediaError, Source, Track, flac, mp3, mp4, ogg, wav, webm};

use super::convert::Converter;
use super::feed::frame_at;
use super::{Error, Frame};
use crate::{aac, flac as flac_sound, mp3 as mp3_sound, opus, vorbis};

/// How long a decoder takes to settle after a jump. Opus needs the longest, for steady tones.
const SETTLE: Duration = Duration::from_millis(200);

#[derive(Clone)]
pub(super) enum Input {
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

enum Bytes {
    File(OsFile),
    Memory(Arc<[u8]>),
}

impl Source for Bytes {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, MediaError> {
        let file = match self {
            Self::Memory(bytes) => return bytes.read_at(at, out),
            Self::File(file) => file,
        };
        let read = |_| MediaError::Damaged;
        file.seek(SeekFrom::Start(at)).map_err(read)?;
        let mut len = 0;
        while len < out.len() {
            match file.read(&mut out[len..]) {
                Ok(0) => break,
                Ok(count) => len += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(MediaError::Damaged),
            }
        }
        Ok(len)
    }
}

enum Reader {
    Mp4(mp4::Reader<Bytes>),
    Webm(webm::Reader<Bytes>),
    Wav(wav::Reader<Bytes>),
    Flac(flac::Reader<Bytes>),
    Ogg(ogg::Reader<Bytes>),
    Mp3(mp3::Reader<Bytes>),
}

/// Does the same with the reader of any kind.
macro_rules! with {
    ($reader:expr, $inner:ident => $done:expr) => {
        match $reader {
            Reader::Mp4($inner) => $done,
            Reader::Webm($inner) => $done,
            Reader::Wav($inner) => $done,
            Reader::Flac($inner) => $done,
            Reader::Ogg($inner) => $done,
            Reader::Mp3($inner) => $done,
        }
    };
}

impl Reader {
    /// Reads the kind of the file from its first bytes.
    fn new(mut bytes: Bytes) -> Result<Self, Error> {
        let mut head = [0; 8];
        bytes.read_at(0, &mut head)?;
        Ok(match &head {
            [b'R', b'I', b'F', b'F', ..] => Self::Wav(wav::Reader::new(bytes)?),
            [0x1A, 0x45, 0xDF, 0xA3, ..] => Self::Webm(webm::Reader::new(bytes, Track::Sound)?),
            [b'f', b'L', b'a', b'C', ..] => Self::Flac(flac::Reader::new(bytes)?),
            [b'O', b'g', b'g', b'S', ..] => Self::Ogg(ogg::Reader::new(bytes)?),
            [_, _, _, _, b'f', b't', b'y', b'p'] => {
                Self::Mp4(mp4::Reader::new(bytes, Track::Sound)?)
            }
            // a tag of titles, which can be before both
            [b'I', b'D', b'3', ..] if flac::Reader::new(&mut bytes).is_ok() => {
                Self::Flac(flac::Reader::new(bytes)?)
            }
            [b'I', b'D', b'3', ..] | [0xFF, 0xE0..=0xFF, ..] => Self::Mp3(mp3::Reader::new(bytes)?),
            _ => Self::Mp4(mp4::Reader::new(bytes, Track::Sound)?),
        })
    }

    fn codec(&self) -> &Codec {
        with!(self, reader => reader.codec())
    }

    fn duration(&self) -> Option<Duration> {
        with!(self, reader => reader.duration())
    }

    fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, MediaError> {
        with!(self, reader => reader.next_packet(packet))
    }

    /// How much of the last packet comes before the start of the file.
    fn early(&self) -> Duration {
        match self {
            Self::Mp4(reader) => reader.early(),
            Self::Webm(reader) => reader.early(),
            Self::Ogg(reader) => reader.early(),
            Self::Mp3(reader) => reader.early(),
            Self::Wav(_) | Self::Flac(_) => Duration::ZERO,
        }
    }

    fn seek(&mut self, time: Duration) -> Result<(), MediaError> {
        match self {
            Self::Mp4(reader) => reader.seek(time),
            Self::Wav(reader) => {
                reader.seek(time);
                Ok(())
            }
            Self::Webm(reader) => reader.seek(time),
            Self::Flac(reader) => reader.seek(time),
            Self::Ogg(reader) => reader.seek(time),
            Self::Mp3(reader) => reader.seek(time),
        }
    }
}

enum Decoder {
    Aac(Box<aac::Decoder>),
    Opus {
        decoder: Box<opus::Decoder>,
        gain: f32,
    },
    Vorbis(Box<vorbis::Decoder>),
    Mp3(Box<mp3_sound::Decoder>),
    Flac(flac_sound::Decoder),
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
                let decoder = mp3_sound::Decoder::new(*channels)?;
                (Self::Mp3(Box::new(decoder)), *rate, *channels)
            }
            Codec::Flac(info) => {
                let decoder = flac_sound::Decoder::new(info)?;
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

pub(super) struct File {
    reader: Reader,
    decoder: Decoder,
    converter: Converter,
    rate: u32,
    channels: usize,
    packet: Vec<u8>,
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

impl File {
    pub(super) fn open(input: &Input) -> Result<Self, Error> {
        let bytes = match input {
            Input::Path(path) => {
                Bytes::File(OsFile::open(path).map_err(|error| Error::file(path, &error))?)
            }
            Input::Bytes(bytes) => Bytes::Memory(Arc::clone(bytes)),
        };
        let reader = Reader::new(bytes)?;
        let (decoder, rate, channels) = Decoder::new(reader.codec())?;
        let mut converter = Converter::new(rate, channels)?;
        if matches!(decoder, Decoder::Aac(_)) {
            converter = converter.with_centre();
        }
        let end = reader.duration();
        Ok(Self {
            converter,
            reader,
            decoder,
            rate,
            channels: channels.into(),
            packet: Vec::new(),
            samples: Vec::new(),
            at: Some(0),
            from: 0,
            end: end.map_or(u64::MAX, |end| frame_at(end, rate)),
            any: false,
        })
    }

    pub(super) fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }

    /// Adds the next packet to `out`, or gives `false` after the last.
    pub(super) fn next(&mut self, out: &mut Vec<Frame>) -> Result<bool, Error> {
        let time = match self.reader.next_packet(&mut self.packet) {
            Ok(time) => time,
            // damaged later on: what was decoded plays
            Err(_) if self.any => None,
            Err(error) => return Err(error.into()),
        };
        let Some(time) = time.filter(|_| self.at.is_none_or(|at| at < self.end)) else {
            return if self.any {
                Ok(false)
            } else {
                Err(Error::Damaged)
            };
        };
        let len = self.samples.len();
        match self.decoder.decode(&self.packet, &mut self.samples) {
            Ok(()) => self.any = true,
            Err(Error::Unsupported) if !self.any => return Err(Error::Unsupported),
            // silence for as long, so that the rest stays in time
            Err(_) => self.samples.resize(len, 0.0),
        }
        let early = usize::try_from(frame_at(self.reader.early(), self.rate)).unwrap_or(usize::MAX);
        let samples = skip(&self.samples, early, self.channels);
        let count = (samples.len() / self.channels) as u64;
        let start = self.at.unwrap_or_else(|| frame_at(time, self.rate));
        // the first packet of some codecs only prepares the next, which tells the time then
        self.at = (count > 0 || self.at.is_some()).then_some(start + count);
        let before = usize::try_from(self.from.saturating_sub(start)).unwrap_or(usize::MAX);
        let kept = usize::try_from(self.end.saturating_sub(start)).unwrap_or(usize::MAX);
        let samples = &samples[..samples.len().min(kept.saturating_mul(self.channels))];
        self.converter
            .push(skip(samples, before, self.channels), out);
        Ok(true)
    }

    pub(super) fn converter(&mut self) -> &mut Converter {
        &mut self.converter
    }

    pub(super) fn go(&mut self, time: Duration) -> Result<(), Error> {
        self.reader.seek(time.saturating_sub(SETTLE))?;
        self.decoder.reset();
        self.at = None;
        self.from = frame_at(time, self.rate);
        Ok(())
    }
}

/// Leaves out the first `count` samples of each channel.
fn skip(samples: &[f32], count: usize, channels: usize) -> &[f32] {
    samples.get(count.saturating_mul(channels)..).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    // not WebM, whose times are whole milliseconds
    const FILES: [&[u8]; 4] = [
        include_bytes!("../../tests/tone.mp4"),
        include_bytes!("../../tests/tone.ogg"),
        include_bytes!("../../tests/tone.mp3"),
        include_bytes!("../../tests/tone.flac"),
    ];

    fn rest(file: &mut File) -> Result<Vec<Frame>, Error> {
        let mut frames = Vec::new();
        while file.next(&mut frames)? {}
        Ok(frames)
    }

    #[test]
    fn a_jump_leads_to_the_sound_that_plays_there() -> Result<(), Error> {
        for bytes in FILES {
            let mut file = File::open(&Input::Bytes(bytes.into()))?;
            let whole = rest(&mut file)?;
            file.converter().reset();
            file.go(Duration::from_millis(250))?;
            let later = rest(&mut file)?;
            // up to where the encoders blur the end
            for (was, is) in whole[12_000..].iter().zip(&later).take(9600) {
                let off = (was[0] - is[0]).abs().max((was[1] - is[1]).abs());
                assert!(off < 0.02, "{was:?} and {is:?}");
            }
        }
        Ok(())
    }
}
