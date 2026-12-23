//! FLAC: the frames of a file and when each plays.

use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use crate::clock::{sample_at, time_of};
use crate::source::{Source, len_of, load, tag_len};
use crate::{Codec, Error};

/// The bytes of a stream's description.
pub(crate) const INFO: usize = 34;
/// The most a frame's header takes.
const HEADER: usize = 16;
/// How much is read at a time.
const CHUNK: usize = 16 << 10;
/// More than the largest frame: 65535 samples of eight channels, as they are.
const MAX_FRAME: usize = 4 << 20;
/// How many samples may be missing between two frames of a damaged file.
const MAX_GAP: u64 = 1 << 20;

/// What the description of a stream tells of all its frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Info {
    /// What the number of a frame counts, in samples of each channel.
    unit: u64,
    pub(crate) rate: u32,
    channels: u8,
    bits: u8,
    /// Samples of each channel, 0 when it is not told.
    pub(crate) len: u64,
}

impl Info {
    pub(crate) fn read(info: &[u8; INFO]) -> Result<Self, Error> {
        let [a, b, c, d] = [info[10], info[11], info[12], info[13]];
        let low = u32::from_be_bytes([info[14], info[15], info[16], info[17]]);
        let rate = u32::from_be_bytes([0, a, b, c]) >> 4;
        if rate == 0 {
            return Err(Error::Damaged);
        }
        let (least, most) = ([info[0], info[1]], [info[2], info[3]]);
        Ok(Self {
            // old files with frames of many sizes count samples, and do not say so in the frames
            unit: if least == most {
                u16::from_be_bytes(most).into()
            } else {
                1
            },
            rate,
            channels: (c >> 1 & 7) + 1,
            bits: ((c & 1) << 4 | d >> 4) + 1,
            len: u64::from(d & 15) << 32 | u64::from(low),
        })
    }

    /// The samples the frame at the start of `bytes` has, `None` when no frame of this stream
    /// starts there.
    pub(crate) fn frame(&self, bytes: &[u8]) -> Option<Range<u64>> {
        let &[0xFF, second @ (0xF8 | 0xF9), sizes, layout] = bytes.first_chunk()? else {
            return None;
        };
        let channels = match layout >> 4 {
            joined @ 8..=10 => 2 + joined / 11,
            more => more + 1,
        };
        let bits = [self.bits, 8, 12, 0, 16, 20, 24, 32][usize::from(layout >> 1 & 7)];
        if layout & 1 != 0 || channels != self.channels || bits != self.bits {
            return None;
        }
        let (number, used) = number(&bytes[4..])?;
        let mut at = 4 + used;
        let mut take = |count: usize| {
            let taken = bytes.get(at..at + count)?;
            at += count;
            Some(taken.iter().fold(0, |v, byte| v << 8 | u64::from(*byte)))
        };
        let len = match sizes >> 4 {
            0 => return None,
            1 => 192,
            size @ 2..=5 => 144 << size,
            6 => take(1)? + 1,
            7 => take(2)? + 1,
            size => 1 << size,
        };
        let rate = match sizes & 15 {
            0 => self.rate.into(),
            12 => take(1)? * 1000,
            13 => take(2)?,
            14 => take(2)? * 10,
            15 => return None,
            rate => {
                let known = [882, 1764, 1920, 80, 160, 220, 240, 320, 441, 480, 960];
                // 22.05 kHz is the only one that is no multiple of 100
                let tens = if rate == 6 {
                    2205
                } else {
                    known[usize::from(rate) - 1] * 10
                };
                tens * 10
            }
        };
        if rate != u64::from(self.rate) || checksum(bytes.get(..=at)?) != 0 {
            return None;
        }
        let start = if second & 1 == 0 {
            number * self.unit
        } else {
            number
        };
        Some(start..start + len)
    }
}

/// The number of a frame or a sample, coded as UTF-8 codes characters, and the bytes it took.
fn number(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let len = match first.leading_ones() as usize {
        0 => return Some((first.into(), 1)),
        len @ 2..=7 => len,
        _ => return None,
    };
    let mut value = u64::from(first) & (0x7F >> len);
    for byte in bytes.get(1..len)? {
        if byte >> 6 != 0b10 {
            return None;
        }
        value = value << 6 | u64::from(byte & 0x3F);
    }
    Some((value, len))
}

/// 0 over a whole header, whose last byte makes it so.
fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| {
        (0..8).fold(sum ^ byte, |sum, _| {
            if sum & 0x80 == 0 {
                sum << 1
            } else {
                sum << 1 ^ 7
            }
        })
    })
}

/// Reads the frames of a FLAC file.
///
/// ```no_run
/// use aurea_media::flac::Reader;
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
    info: Info,
    /// Where the frames start.
    data: u64,
    /// Where the next one is looked for.
    at: u64,
}

/// A frame in the file.
struct Found {
    at: u64,
    samples: Range<u64>,
}

impl<S: Source> Reader<S> {
    /// Reads the file's description.
    pub fn new(mut source: S) -> Result<Self, Error> {
        let mut at = tag_len(&mut source)?;
        let mut head = [0; 4];
        if source.read_at(at, &mut head)? < 4 || head != *b"fLaC" {
            return Err(Error::Damaged);
        }
        at += 4;
        let mut found = None;
        loop {
            if source.read_at(at, &mut head)? < 4 {
                return Err(Error::Damaged);
            }
            let [kind, a, b, c] = head;
            at += 4;
            if kind & 0x7F == 0 {
                let mut info = [0; INFO];
                if source.read_at(at, &mut info)? < INFO {
                    return Err(Error::Damaged);
                }
                found = Some(info);
            }
            at += u64::from(u32::from_be_bytes([0, a, b, c]));
            // the highest bit marks the last part
            if kind & 0x80 != 0 {
                break;
            }
        }
        let info = found.ok_or(Error::Damaged)?;
        Ok(Self {
            source,
            codec: Codec::Flac(info),
            info: Info::read(&info)?,
            data: at,
            at,
        })
    }

    /// What the packets hold, always [`Codec::Flac`].
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// How long the file plays, when it says so.
    pub fn duration(&self) -> Option<Duration> {
        (self.info.len != 0).then(|| time_of(self.info.len, self.info.rate))
    }

    /// Reads the next packet into `packet`, and gives when it plays. `None` after the last one.
    pub fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, Error> {
        packet.clear();
        let Some(found) = self.find(self.at)? else {
            return Ok(None);
        };
        let whole = self.read_frame(&found, packet)?;
        self.at = found.at + whole as u64;
        packet.truncate(whole);
        Ok(Some(time_of(found.samples.start, self.info.rate)))
    }

    /// Goes to the packet that plays at `time`, or to the last one.
    pub fn seek(&mut self, time: Duration) -> Result<(), Error> {
        let target = sample_at(time, self.info.rate);
        let (mut low, mut high) = (self.data, len_of(&mut self.source)?);
        while high.saturating_sub(low) > CHUNK as u64 {
            let middle = low + (high - low) / 2;
            match self.find(middle)? {
                Some(found) if found.samples.start <= target => low = found.at,
                _ => high = middle,
            }
        }
        self.at = low;
        while let Some(found) = self.find(self.at)? {
            if found.samples.end > target {
                self.at = found.at;
                break;
            }
            // the last frame that starts early enough
            let Some(next) = self.find(found.at + 1)? else {
                self.at = found.at;
                break;
            };
            self.at = next.at;
        }
        Ok(())
    }

    /// The first frame at or after `at`, `None` when there is none near.
    fn find(&mut self, at: u64) -> Result<Option<Found>, Error> {
        let mut buffer = Vec::new();
        for chunk in 0..MAX_FRAME / CHUNK {
            let at = at + (chunk * CHUNK) as u64;
            // with the start of the next chunk, for a header across both
            let whole = load(
                &mut self.source,
                at,
                (CHUNK + HEADER) as u64,
                u64::MAX,
                &mut buffer,
            )?;
            for place in syncs(&buffer) {
                if let Some(samples) = self.info.frame(&buffer[place..]) {
                    let at = at + place as u64;
                    return Ok(Some(Found { at, samples }));
                }
            }
            if !whole {
                break;
            }
        }
        Ok(None)
    }

    /// Reads from the start of `found` to the next frame or further, and gives where that is.
    fn read_frame(&mut self, found: &Found, packet: &mut Vec<u8>) -> Result<usize, Error> {
        let start = found.samples.start;
        let mut from = HEADER / 2;
        while packet.len() < MAX_FRAME {
            let len = packet.len();
            packet.try_reserve(CHUNK).map_err(|_| Error::TooLarge)?;
            packet.resize(len + CHUNK, 0);
            let read = self
                .source
                .read_at(found.at + len as u64, &mut packet[len..])?;
            packet.truncate(len + read);
            for place in syncs(packet.get(from..).unwrap_or(&[])) {
                let next = self.info.frame(&packet[from + place..]);
                if next.is_some_and(|next| next.start > start && next.start - start <= MAX_GAP) {
                    return Ok(from + place);
                }
            }
            if read < CHUNK {
                // the decoder finds the end of the last one
                return Ok(packet.len());
            }
            from = packet.len() - HEADER;
        }
        Err(Error::Damaged)
    }
}

/// Where frames may start in `bytes`.
fn syncs(bytes: &[u8]) -> impl Iterator<Item = usize> {
    let pairs = bytes.windows(2).enumerate();
    pairs.filter_map(|(at, pair)| matches!(pair, [0xFF, 0xF8 | 0xF9]).then_some(at))
}
