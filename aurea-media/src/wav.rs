//! WAV: samples as they are, some in each packet.

use alloc::vec::Vec;
use core::time::Duration;

use crate::pcm::{Format, Layout};
use crate::source::{Source, load};
use crate::{Codec, Error};

/// The samples of each channel in a packet.
const FRAMES: u32 = 1024;

/// The most a format takes.
const MAX_FORMAT: u64 = 1 << 10;

/// Reads the sound of a WAV file.
///
/// ```no_run
/// use aurea_media::wav::Reader;
///
/// # fn f(file: Vec<u8>) -> Result<(), aurea_media::Error> {
/// let mut reader = Reader::new(file)?;
/// let mut packet = Vec::new();
/// while let Some(time) = reader.next_packet(&mut packet)? {
///     println!("{time:?}: {} bytes of {:?}", packet.len(), reader.codec());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Reader<S> {
    source: S,
    codec: Codec,
    rate: u32,
    /// The bytes of a sample of all channels.
    frame: u32,
    /// Where the samples start.
    data: u64,
    /// How many each channel has.
    len: u64,
    /// The next one.
    next: u64,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn read_format(bytes: &[u8]) -> Result<Layout, Error> {
    let short = |at| u16_at(bytes, at).ok_or(Error::Damaged);
    let mut kind = short(0)?;
    let bits = short(14)?;
    if kind == 0xFFFE {
        // the kind is at the start of an identifier
        kind = short(24)?;
    }
    let format = match (kind, bits) {
        (1, 8) => Format::U8,
        (1, 16) => Format::I16,
        (1, 24) => Format::I24,
        (1, 32) => Format::I32,
        (3, 32) => Format::F32,
        (3, 64) => Format::F64,
        _ => return Err(Error::Unsupported),
    };
    let channels = u8::try_from(short(2)?).map_err(|_| Error::Unsupported)?;
    let rate = u32_at(bytes, 4).ok_or(Error::Damaged)?;
    if channels == 0 || rate == 0 {
        return Err(Error::Damaged);
    }
    Ok(Layout {
        rate,
        channels,
        format,
    })
}

impl<S: Source> Reader<S> {
    /// Reads the file's description. [`Error::Unsupported`] when the samples are compressed.
    pub fn new(mut source: S) -> Result<Self, Error> {
        let mut head = [0; 12];
        if source.read_at(0, &mut head)? < 12 || !head.starts_with(b"RIFF") || head[8..] != *b"WAVE"
        {
            return Err(Error::Unsupported);
        }
        let (mut at, mut layout) = (12, None);
        loop {
            let mut head = [0; 8];
            if source.read_at(at, &mut head)? < 8 {
                return Err(Error::Damaged);
            }
            let size = u32_at(&head, 4).ok_or(Error::Damaged)?;
            at += 8;
            match (&head[..4], layout) {
                (b"fmt ", _) => {
                    let mut format = Vec::new();
                    if !load(&mut source, at, size.into(), MAX_FORMAT, &mut format)? {
                        return Err(Error::Damaged);
                    }
                    layout = Some(read_format(&format)?);
                }
                (b"data", Some(layout)) => return Ok(Self::with(source, layout, at, size)),
                _ => {}
            }
            // chunks start at even places
            at += u64::from(size) + u64::from(size & 1);
        }
    }

    fn with(source: S, layout: Layout, data: u64, size: u32) -> Self {
        let frame = u32::from(layout.channels) * layout.format.size();
        // a file written as it was recorded may not say how long it is
        let len = if size == 0 || size == u32::MAX {
            u64::MAX
        } else {
            u64::from(size / frame)
        };
        Self {
            source,
            codec: Codec::Pcm(layout),
            rate: layout.rate,
            frame,
            data,
            len,
            next: 0,
        }
    }

    /// What the packets hold, always [`Codec::Pcm`].
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// How long the file plays, when it says so.
    pub fn duration(&self) -> Option<Duration> {
        (self.len != u64::MAX).then(|| self.time(self.len))
    }

    fn time(&self, frames: u64) -> Duration {
        let rate = u64::from(self.rate);
        Duration::from_secs(frames / rate)
            + Duration::from_nanos(frames % rate * 1_000_000_000 / rate)
    }

    /// Reads the next packet into `packet`, and gives when it plays. `None` after the last one.
    pub fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, Error> {
        packet.clear();
        let count = self.len.saturating_sub(self.next).min(FRAMES.into());
        let size = usize::try_from(count * u64::from(self.frame)).map_err(|_| Error::TooLarge)?;
        packet.resize(size, 0);
        let at = self.data + self.next * u64::from(self.frame);
        let read = self.source.read_at(at, packet)?;
        let whole = read - read % self.frame as usize;
        packet.truncate(whole);
        if whole == 0 {
            return Ok(None);
        }
        let time = self.time(self.next);
        self.next += whole as u64 / u64::from(self.frame);
        Ok(Some(time))
    }

    /// Goes to the sample at `time`, or to the end when that is earlier.
    pub fn seek(&mut self, time: Duration) {
        let frame = time.as_nanos() * u128::from(self.rate) / 1_000_000_000;
        // so far that no place in a file overflows
        self.next = u64::try_from(frame)
            .unwrap_or(u64::MAX)
            .min(self.len)
            .min(u64::MAX >> 20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of 16 bits, with a chunk of an odd size before the samples.
    fn file(channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        file.extend(channels.to_le_bytes());
        file.extend(8000_u32.to_le_bytes());
        file.extend([0; 6]);
        file.extend(16_u16.to_le_bytes());
        file.extend(b"LIST\x03\0\0\0abc\0data");
        let size = u32::try_from(samples.len() * 2).expect("small");
        file.extend(size.to_le_bytes());
        file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        file
    }

    #[test]
    fn packets_hold_all_samples_in_time() {
        let samples: Vec<i16> = (0..6000).collect();
        let mut reader = Reader::new(file(2, &samples)).expect("a file");
        assert_eq!(reader.duration(), Some(Duration::from_millis(375)));
        let (mut packet, mut all) = (Vec::new(), Vec::new());
        while let Some(time) = reader.next_packet(&mut packet).expect("read") {
            assert_eq!(time, Duration::from_micros(all.len() as u64 / 4 * 125));
            all.extend_from_slice(&packet);
        }
        let read = all.as_chunks::<2>().0.iter().copied();
        assert!(read.map(i16::from_le_bytes).eq(samples));
        reader.seek(Duration::from_millis(250));
        assert!(reader.next_packet(&mut packet).expect("read").is_some());
        assert_eq!(packet[..2], 4000_i16.to_le_bytes());
    }

    #[test]
    fn a_file_cut_short_never_panics() {
        let whole = file(1, &[1, 2, 3]);
        for len in 0..whole.len() {
            let Ok(mut reader) = Reader::new(whole[..len].to_vec()) else {
                continue;
            };
            let mut packet = Vec::new();
            while reader.next_packet(&mut packet).expect("read").is_some() {}
        }
    }
}
