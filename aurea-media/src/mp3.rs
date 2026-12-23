//! MP3: the frames of a file and when each plays.

use alloc::vec::Vec;
use core::time::Duration;

use crate::clock::{sample_at, time_of};
use crate::source::{Source, load, tag_len};
use crate::{Codec, Error};

/// The bytes of a header.
const HEAD: usize = 4;
/// More than the largest frame.
const MAX_FRAME: usize = 2 << 10;
/// How much is read at a time to look for a frame, and how far.
const CHUNK: usize = 16 << 10;
const MAX_GAP: u64 = 1 << 20;
/// Every so many frames their place is kept.
const STEP: u64 = 32;
/// The samples a decoder is late.
const LATE: u64 = 529;
/// The frames before one that its sound can start in, at a rate where they are not tiny.
const SETTLE: u64 = 10;

/// What a frame's header tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) rate: u32,
    pub(crate) channels: u8,
    /// The samples of each channel.
    pub(crate) len: u32,
    /// The bytes with the header.
    pub(crate) size: usize,
}

impl Frame {
    /// `None` when no frame of the third layer starts with `head`, or one that does not tell its
    /// size.
    pub(crate) fn read(head: [u8; HEAD]) -> Option<Self> {
        const FIRST: [u32; 14] = [
            32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ];
        const LATER: [u32; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
        let [first, second, third, last] = head;
        let version = second >> 3 & 3;
        if first != 0xFF || second >> 5 != 7 || version == 1 || second >> 1 & 3 != 1 {
            return None;
        }
        let is_full = version == 3;
        let speeds = if is_full { FIRST } else { LATER };
        let speed = speeds.get(usize::from(third >> 4).checked_sub(1)?)? * 1000;
        let rate = [44_100, 48_000, 32_000].get(usize::from(third >> 2 & 3))?;
        let rate = rate >> [2, 0, 1, 0][usize::from(version)];
        let len = if is_full { 1152 } else { 576 };
        let size = len / 8 * speed / rate + u32::from(third >> 1 & 1);
        Some(Self {
            rate,
            channels: if last >> 6 == 3 { 1 } else { 2 },
            len,
            size: usize::try_from(size).ok()?,
        })
    }

    /// Whether the two can be in one stream. Some change between one and two channels.
    fn fits(&self, other: &Self) -> bool {
        self.rate == other.rate
    }
}

/// Reads the frames of an MP3 file.
///
/// ```no_run
/// use aurea_media::mp3::Reader;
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
    frame: Frame,
    /// The samples before the start of the file and those it plays.
    delay: u64,
    len: u64,
    early: Duration,
    /// Where every `STEP`th frame known so far starts.
    places: Vec<u64>,
    /// The next frame, and where it is looked for.
    next: u64,
    at: u64,
}

impl<S: Source> Reader<S> {
    /// Finds the first frame. Without a description in it, all are looked at once.
    pub fn new(mut source: S) -> Result<Self, Error> {
        let start = tag_len(&mut source)?;
        let mut reader = Self {
            source,
            codec: Codec::Vp8,
            frame: Frame {
                rate: 1,
                channels: 0,
                len: 0,
                size: 0,
            },
            delay: 0,
            len: 0,
            early: Duration::ZERO,
            places: Vec::new(),
            next: 0,
            at: start,
        };
        let (at, frame) = reader.find(start, None)?.ok_or(Error::Damaged)?;
        reader.frame = frame;
        reader.codec = Codec::Mp3 {
            rate: frame.rate,
            channels: frame.channels,
        };
        reader.at = at;
        if !reader.read_description(at)? {
            while reader.advance()?.is_some() {}
            reader.len = reader.next * u64::from(frame.len);
            reader.go(0);
        }
        Ok(reader)
    }

    /// What the packets hold, always [`Codec::Mp3`].
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// How long the file plays.
    pub fn duration(&self) -> Option<Duration> {
        Some(time_of(self.len, self.frame.rate))
    }

    /// How much of the last packet comes before the start of the file. It is decoded for what
    /// follows, not played.
    pub fn early(&self) -> Duration {
        self.early
    }

    /// Reads the next packet into `packet`, and gives when it plays. `None` after the last one.
    pub fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, Error> {
        packet.clear();
        let start = self.next * u64::from(self.frame.len);
        let Some((at, frame)) = self.advance()? else {
            return Ok(None);
        };
        if !load(
            &mut self.source,
            at,
            frame.size as u64,
            MAX_FRAME as u64,
            packet,
        )? {
            return Ok(None);
        }
        self.early = time_of(self.delay.saturating_sub(start), self.frame.rate);
        Ok(Some(time_of(
            start.saturating_sub(self.delay),
            self.frame.rate,
        )))
    }

    /// Goes to a packet some way before `time`: the sound of one can start in those before.
    pub fn seek(&mut self, time: Duration) -> Result<(), Error> {
        let sample = sample_at(time, self.frame.rate).min(self.len) + self.delay;
        let frame = (sample / u64::from(self.frame.len)).saturating_sub(SETTLE);
        let known = (self.places.len() as u64).saturating_sub(1) * STEP;
        self.go(frame.min(known));
        while self.next < frame && self.advance()?.is_some() {}
        Ok(())
    }

    /// Goes to the last frame at or before `frame` whose place was kept.
    fn go(&mut self, frame: u64) {
        let step = usize::try_from(frame / STEP).unwrap_or(0);
        if let Some(at) = self.places.get(step) {
            (self.next, self.at) = (step as u64 * STEP, *at);
        }
    }

    /// Goes past the next frame, and gives where it is.
    fn advance(&mut self) -> Result<Option<(u64, Frame)>, Error> {
        let Some((at, frame)) = self.find(self.at, Some(self.frame))? else {
            return Ok(None);
        };
        if self.next == self.places.len() as u64 * STEP {
            self.places.push(at);
        }
        self.next += 1;
        self.at = at + frame.size as u64;
        Ok(Some((at, frame)))
    }

    fn frame_at(&mut self, at: u64) -> Result<Option<Frame>, Error> {
        let mut head = [0; HEAD];
        let read = self.source.read_at(at, &mut head)?;
        Ok(Frame::read(head).filter(|_| read == HEAD))
    }

    /// The first frame at or after `at` that fits `like`.
    fn find(&mut self, at: u64, like: Option<Frame>) -> Result<Option<(u64, Frame)>, Error> {
        let fits = |frame: &Frame| like.is_none_or(|like| like.fits(frame));
        // in a good file it is right there
        if let Some(frame) = self.frame_at(at)?.filter(fits)
            && like.is_some()
        {
            return Ok(Some((at, frame)));
        }
        let (mut from, mut chunk) = (at, Vec::new());
        while from - at <= MAX_GAP {
            let whole = load(&mut self.source, from, CHUNK as u64, u64::MAX, &mut chunk)?;
            for (place, head) in chunk.windows(HEAD).enumerate() {
                let head = head.first_chunk().and_then(|head| Frame::read(*head));
                let Some(frame) = head.filter(fits) else {
                    continue;
                };
                // other bytes can look like one, but not with another after them
                let place = from + place as u64;
                let after = self.frame_at(place + frame.size as u64)?;
                if after.is_some_and(|after| after.fits(&frame)) {
                    return Ok(Some((place, frame)));
                }
            }
            if !whole {
                break;
            }
            from += (CHUNK - HEAD + 1) as u64;
        }
        // the only one there is
        let lone = self.frame_at(at)?.filter(fits);
        Ok(lone.map(|frame| (at, frame)))
    }

    /// Reads what encoders put into a silent first frame: how many follow, and how much of them is
    /// not to be played. Gives `false` when there is no such frame.
    fn read_description(&mut self, at: u64) -> Result<bool, Error> {
        let mut bytes = Vec::new();
        if !load(
            &mut self.source,
            at,
            self.frame.size as u64,
            MAX_FRAME as u64,
            &mut bytes,
        )? {
            return Ok(false);
        }
        let side = match (self.frame.len, self.frame.channels) {
            (1152, 1) | (576, 2) => 17,
            (1152, _) => 32,
            _ => 9,
        };
        let Some(tag) = bytes
            .get(HEAD + side..)
            .filter(|tag| tag.starts_with(b"Xing") || tag.starts_with(b"Info"))
        else {
            return Ok(false);
        };
        let number = |at: usize| {
            let bytes = tag.get(at..)?.first_chunk()?;
            Some(u32::from_be_bytes(*bytes))
        };
        let flags = number(4).unwrap_or(0);
        self.at = at + self.frame.size as u64;
        let Some(frames) = number(8).filter(|_| flags & 1 == 1) else {
            // it is silent all the same
            return Ok(false);
        };
        // what follows depends on the flags: frames, bytes, 100 places and a quality
        let sizes = [4, 4, 100, 4];
        let skipped = (0..4)
            .filter(|bit| flags >> bit & 1 == 1)
            .map(|bit| sizes[bit]);
        let encoder = 8 + skipped.sum::<usize>();
        let trim = tag.get(encoder + 21..).and_then(<[u8]>::first_chunk);
        let has_trim = tag.get(encoder).is_some_and(|first| *first != 0);
        let (delay, padding) = trim.filter(|_| has_trim).map_or((0, 0), |[a, b, c]| {
            let both = u32::from_be_bytes([0, *a, *b, *c]);
            (u64::from(both >> 12) + LATE, u64::from(both & 0xFFF))
        });
        let all = u64::from(frames) * u64::from(self.frame.len);
        // the padding has what the decoder is late
        let end = padding.saturating_sub(LATE);
        (self.delay, self.len) = (delay, all.saturating_sub(delay + end));
        Ok(true)
    }
}
