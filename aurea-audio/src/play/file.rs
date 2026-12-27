//! The sound of a file, decoded as it plays.

use std::fs::File as OsFile;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aurea_media::{Codec, Error as MediaError, Source, Track, flac, mp3, mp4, ogg, wav, webm};

use super::convert::Converter;
use super::decoding::{Decoding, SETTLE};
use super::{Error, Frame};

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
    /// Reads the kind of the file from its first bytes. `track` counts those of sound.
    fn new(mut bytes: Bytes, track: usize) -> Result<Self, Error> {
        let mut head = [0; 8];
        bytes.read_at(0, &mut head)?;
        let sound = match &head {
            [b'R', b'I', b'F', b'F', ..] => Self::Wav(wav::Reader::new(bytes)?),
            [0x1A, 0x45, 0xDF, 0xA3, ..] => {
                Self::Webm(webm::Reader::nth(bytes, Track::Sound, track)?)
            }
            [b'f', b'L', b'a', b'C', ..] => Self::Flac(flac::Reader::new(bytes)?),
            [b'O', b'g', b'g', b'S', ..] => Self::Ogg(ogg::Reader::new(bytes)?),
            [_, _, _, _, b'f', b't', b'y', b'p'] => {
                Self::Mp4(mp4::Reader::nth(bytes, Track::Sound, track)?)
            }
            // a tag of titles, which can be before both
            [b'I', b'D', b'3', ..] if flac::Reader::new(&mut bytes).is_ok() => {
                Self::Flac(flac::Reader::new(bytes)?)
            }
            [b'I', b'D', b'3', ..] | [0xFF, 0xE0..=0xFF, ..] => Self::Mp3(mp3::Reader::new(bytes)?),
            _ => Self::Mp4(mp4::Reader::nth(bytes, Track::Sound, track)?),
        };
        // the others have one
        if track > 0 && !matches!(sound, Self::Mp4(_) | Self::Webm(_)) {
            return Err(Error::Unsupported);
        }
        Ok(sound)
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

    /// How much of the last packet is not played at its end.
    fn late(&self) -> Duration {
        match self {
            Self::Webm(reader) => reader.late(),
            _ => Duration::ZERO,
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

pub(super) struct File {
    reader: Reader,
    decoding: Decoding,
    packet: Vec<u8>,
}

impl File {
    pub(super) fn open(input: &Input, track: usize) -> Result<Self, Error> {
        let bytes = match input {
            Input::Path(path) => {
                Bytes::File(OsFile::open(path).map_err(|error| Error::file(path, &error))?)
            }
            Input::Bytes(bytes) => Bytes::Memory(Arc::clone(bytes)),
        };
        let reader = Reader::new(bytes, track)?;
        Ok(Self {
            decoding: Decoding::new(reader.codec(), reader.duration())?,
            reader,
            packet: Vec::new(),
        })
    }

    pub(super) fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }

    /// Adds the next packet to `out`, or gives `false` after the last.
    pub(super) fn next(&mut self, out: &mut Vec<Frame>) -> Result<bool, Error> {
        let has_any = self.decoding.has_any();
        let time = match self.reader.next_packet(&mut self.packet) {
            Ok(time) => time,
            // damaged later on: what was decoded plays
            Err(_) if has_any => None,
            Err(error) => return Err(error.into()),
        };
        let Some(time) = time.filter(|_| !self.decoding.is_over()) else {
            return if has_any {
                Ok(false)
            } else {
                Err(Error::Damaged)
            };
        };
        let early = self.reader.early();
        let late = self.reader.late();
        self.decoding.decode(&self.packet, time, early, late, out)?;
        Ok(true)
    }

    pub(super) fn converter(&mut self) -> &mut Converter {
        self.decoding.converter()
    }

    pub(super) fn go(&mut self, time: Duration) -> Result<(), Error> {
        self.reader.seek(time.saturating_sub(SETTLE))?;
        self.decoding.reset();
        self.decoding.go(time);
        Ok(())
    }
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
    fn only_the_tracks_that_are_there_open() {
        let two: &[u8] = include_bytes!("../../../aurea-video/tests/tracks.webm");
        assert!(File::open(&Input::Bytes(two.into()), 1).is_ok());
        for bytes in FILES.into_iter().chain([two]) {
            assert!(File::open(&Input::Bytes(bytes.into()), 2).is_err());
        }
    }

    #[test]
    fn it_starts_over_as_it_started_and_plays_no_padding() -> Result<(), Error> {
        let webm: &[u8] = include_bytes!("../../tests/tone.webm");
        for bytes in FILES.into_iter().chain([webm]) {
            let mut file = File::open(&Input::Bytes(bytes.into()), 0)?;
            let whole = rest(&mut file)?;
            // half a second, but for what the change of rate holds back
            assert!((23_950..=24_000).contains(&whole.len()), "{}", whole.len());
            file.converter().reset();
            file.go(Duration::ZERO)?;
            assert!(rest(&mut file)? == whole);
        }
        Ok(())
    }

    #[test]
    fn a_jump_leads_to_the_sound_that_plays_there() -> Result<(), Error> {
        for bytes in FILES {
            let mut file = File::open(&Input::Bytes(bytes.into()), 0)?;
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
