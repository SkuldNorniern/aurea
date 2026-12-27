//! Media that comes in pieces, as an app downloads it: MP4 in fragments, WebM, or MPEG-TS.

mod parts;
#[cfg(feature = "std")]
mod source;
mod store;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use crate::seal::Keys;
use crate::{Codec, Error, Track};
use parts::Parts;
use store::Store;

pub(crate) use parts::{Found, Piece, Step};
#[cfg(feature = "std")]
pub(crate) use source::WeakSource;
#[cfg(feature = "std")]
pub use source::{MediaBuffer, MediaReader, MediaSource};

/// What the packets of a track are, from the start of a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Format {
    /// What the packets hold.
    pub codec: Codec,
    /// Width and height in pixels, 0 for sound.
    pub size: (u32, u32),
    /// How often to turn the pictures by 90 degrees clockwise to show them, 0 to 3.
    pub quarter_turns: u8,
    /// How the light of the pictures follows their samples, a `transfer_characteristics` code point
    /// of ITU-T H.273: 16 and 18 are HDR. 2 when the stream does not tell.
    pub transfer: u8,
}

/// A packet of a [`Buffer`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Packet {
    /// When it shows.
    pub time: Duration,
    /// How much of it comes before the start. It is decoded for what follows, not played.
    pub early: Duration,
    /// How much of its end is not played either.
    pub late: Duration,
    /// Whether decoding can start at it.
    pub is_key: bool,
    /// The packet.
    pub data: Arc<[u8]>,
    /// The same one for all packets up to a change.
    pub format: Arc<Format>,
}

/// What [`Buffer::next`] has.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Next {
    /// The next packet.
    Packet(Packet),
    /// It has not come yet.
    Waiting,
    /// There are no more.
    End,
    /// It does not come, as told to [`MediaSource::fail`].
    #[cfg(feature = "std")]
    Failed(Error),
}

/// A place in a track of a [`Buffer`]. It stays right while parts come and go.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cursor {
    /// The last packet read.
    last: Option<store::Place>,
    /// Where reading starts when there is none, in nanoseconds.
    goal: i64,
    /// How much earlier than that it may start.
    lead: i64,
}

impl Cursor {
    /// Reads from the last key frame at or before `time`.
    pub fn at(time: Duration) -> Self {
        Self {
            last: None,
            goal: nanos(time),
            lead: 0,
        }
    }

    /// Starts this much earlier where that is there, for a decoder that takes a while to settle.
    #[must_use]
    pub fn with_lead(mut self, lead: Duration) -> Self {
        self.lead = nanos(lead);
        self
    }
}

/// The packets of a stream whose parts the app adds in any order: the start of the stream, then
/// fragments of MP4 or clusters of WebM. MPEG-TS, and AAC or MP3 with the time in a tag before it, as
/// HLS has them, need no start. It is what a browser calls a `SourceBuffer`.
///
/// A part takes the place of what was there at its time, so a stream goes on in another quality
/// after the start of that one is added.
///
/// ```no_run
/// use std::time::Duration;
/// use aurea_media::{Track, stream::{Buffer, Cursor, Next}};
///
/// # fn f(start: &[u8], part: &[u8]) -> Result<(), aurea_media::Error> {
/// let mut buffer = Buffer::new();
/// buffer.append(start)?;
/// buffer.append(part)?;
/// let mut cursor = Cursor::at(Duration::ZERO);
/// while let Next::Packet(packet) = buffer.next(Track::Video, &mut cursor) {
///     println!("{:?}: {} bytes", packet.time, packet.data.len());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default)]
pub struct Buffer {
    parts: Parts,
    video: Store,
    sound: Store,
    keys: Keys,
    offset: i64,
    is_over: bool,
}

impl Buffer {
    /// An empty one.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the next bytes, cut anywhere. Packets are there as soon as they are whole.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for a stream with neither a picture nor sound in a codec read here,
    /// and [`Error::Damaged`] when the bytes make no sense. [`abort`](Self::abort) goes on after
    /// it.
    pub fn append(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.is_over = false;
        self.parts.add(bytes)?;
        self.store()
    }

    /// Puts the packets found in what was added where they belong.
    fn store(&mut self) -> Result<(), Error> {
        while let Some(found) = self.parts.next()? {
            match found {
                Found::Format(track, format) => {
                    if let Some(store) = self.track_mut(track) {
                        store.set_format(format);
                    }
                }
                Found::Key(id) => self.keys.want(id),
                Found::Packet(track, packet) => {
                    let offset = self.offset;
                    if let Some(store) = self.track_mut(track) {
                        store.push(packet, offset)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// What was added ends a part, and the next bytes start another. Only MPEG-TS needs this: its
    /// last packets do not tell that they are whole.
    ///
    /// # Errors
    ///
    /// Those of [`append`](Self::append).
    pub fn end_part(&mut self) -> Result<(), Error> {
        self.parts.finish()?;
        self.store()
    }

    /// Forgets the part that is not whole. The next bytes start another.
    pub fn abort(&mut self) {
        self.parts.abort();
        self.video.end_group();
        self.sound.end_group();
    }

    /// Adds this many nanoseconds to the times in the parts that follow. 0 at the start.
    pub fn set_offset(&mut self, nanoseconds: i64) {
        self.offset = nanoseconds;
        self.video.end_group();
        self.sound.end_group();
    }

    /// No more parts follow, unless one is added.
    pub fn finish(&mut self) {
        // what is before a damaged end still plays
        let _ = self.end_part();
        self.is_over = true;
    }

    /// Gives the key called `id`, for packets that are encrypted as `cenc`, `cbcs` or WebM have it.
    /// It can come after them: reading waits at the first one whose key is not there.
    pub fn add_key(&mut self, id: [u8; 16], key: [u8; 16]) {
        self.keys.add(id, key);
    }

    /// The keys that were asked for so far and not [added](Self::add_key).
    pub fn missing_keys(&self) -> Vec<[u8; 16]> {
        self.keys.missing().collect()
    }

    /// Drops what shows from `range.start` up to `range.end`, and the pictures that need it.
    pub fn remove(&mut self, range: Range<Duration>) {
        let (start, end) = (nanos(range.start), nanos(range.end));
        self.video.remove(start, end);
        self.sound.remove(start, end);
    }

    /// Goes past what is missing in `range`, as when a part of the stream is damaged. Without it,
    /// reading waits there.
    pub fn skip(&mut self, range: Range<Duration>) {
        let (start, end) = (nanos(range.start), nanos(range.end));
        self.video.skip(start, end);
        self.sound.skip(start, end);
    }

    /// What there is of a track, in order. Empty before its first packet.
    pub fn buffered(&self, track: Track) -> Vec<Range<Duration>> {
        self.track(track).map(Store::buffered).unwrap_or_default()
    }

    /// The earliest that anything shows, in nanoseconds. It can be before 0.
    #[cfg(feature = "std")]
    pub(crate) fn start(&self) -> Option<i64> {
        let starts = [self.video.first(), self.sound.first()];
        starts.into_iter().flatten().min()
    }

    /// The bytes all packets take.
    pub fn len(&self) -> usize {
        self.video.len() + self.sound.len()
    }

    /// Whether it has no packets.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The format of the last start that was added, `None` when no such track was in it.
    pub fn format(&self, track: Track) -> Option<&Arc<Format>> {
        self.track(track)?.format()
    }

    /// The packet after the last one read at `cursor`, in the order to decode.
    ///
    /// After a change to what was read, it is the key frame before that packet: pictures from
    /// there up to it have been seen.
    pub fn next(&self, track: Track, cursor: &mut Cursor) -> Next {
        match self.track(track) {
            Some(store) => store.next(cursor, self.is_over, &self.keys),
            None => Next::End,
        }
    }

    /// The earliest time that packets not read yet may have. A picture that shows before can be
    /// shown. `None` when there are no more.
    pub fn earliest(&self, track: Track, cursor: &Cursor) -> Option<Duration> {
        self.track(track)?.earliest(cursor, self.is_over)
    }

    /// `None` for subtitles, which it does not keep.
    fn track(&self, track: Track) -> Option<&Store> {
        match track {
            Track::Video => Some(&self.video),
            Track::Sound => Some(&self.sound),
            Track::Subtitles => None,
        }
    }

    fn track_mut(&mut self, track: Track) -> Option<&mut Store> {
        match track {
            Track::Video => Some(&mut self.video),
            Track::Sound => Some(&mut self.sound),
            Track::Subtitles => None,
        }
    }
}

/// `time` in nanoseconds, 292 years at most.
fn nanos(time: Duration) -> i64 {
    i64::try_from(time.as_nanos()).unwrap_or(i64::MAX)
}

/// The time at `nanos`, or the start when it is before.
fn duration(nanos: i64) -> Duration {
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(0))
}
