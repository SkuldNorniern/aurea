//! WebM: the packets of a track and when each plays. Read as it plays, so a long file is never held
//! in memory.

#[cfg(feature = "std")]
mod cues;
mod stream;

use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use crate::ogg::read_opus;
use crate::seal::KeyId;
use crate::source::{MAX_PACKET, Source, load};
use crate::subtitles::{Format, Subtitles};
use crate::{Codec, Error, Label, Track, UNTOLD, av1};

#[cfg(feature = "std")]
pub(crate) use cues::read_index;
pub(crate) use stream::Stream;

/// What a file starts with.
pub(crate) const START: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

const EBML: u32 = u32::from_be_bytes(START);
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TIMECODE_SCALE: u32 = 0x2A_D7B1;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const CODEC: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const CODEC_DELAY: u32 = 0x56AA;
const DEFAULT_DURATION: u32 = 0x23_E383;
const VIDEO: u32 = 0xE0;
const COLOUR: u32 = 0x55B0;
const TRANSFER: u32 = 0x55BA;
const WIDTH: u32 = 0xB0;
const HEIGHT: u32 = 0xBA;
pub(crate) const CLUSTER: u32 = 0x1F43_B675;
const TIMECODE: u32 = 0xE7;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const SIMPLE_BLOCK: u32 = 0xA3;
const REFERENCE: u32 = 0xFB;
const DISCARD: u32 = 0x75A2;
const BLOCK_DURATION: u32 = 0x9B;
const NAME: u32 = 0x536E;
const LANGUAGE: u32 = 0x22_B59C;
const LONG_LANGUAGE: u32 = 0x22_B59D;
const IS_DEFAULT: u32 = 0x88;
const ENCODINGS: u32 = 0x6D80;
const ENCODING: u32 = 0x6240;
const ENCRYPTION: u32 = 0x5035;
const KEY: u32 = 0x47E2;

/// The most the description of a file's tracks may take.
const MAX_DESCRIPTION: u64 = 1 << 20;

/// An element's identity, where its data starts, and its length when the file gives one.
#[derive(Clone, Copy, Debug)]
struct Element {
    id: u32,
    data: u64,
    len: Option<u64>,
}

impl Element {
    /// Where the next element starts. Only elements that contain others may have no length.
    fn end(self) -> Result<u64, Error> {
        self.len
            .and_then(|len| self.data.checked_add(len))
            .ok_or(Error::Damaged)
    }
}

/// Where reading goes on, and the time of the cluster around it.
#[derive(Clone, Copy, Debug)]
struct Place {
    at: u64,
    cluster: u64,
}

/// A block of the track.
struct Block {
    /// In ticks of the file.
    time: u64,
    data: u64,
    len: u64,
    /// Whether more is told of it after it.
    is_grouped: bool,
}

/// The start of a block.
struct BlockHead {
    /// How many ticks after its cluster it shows.
    offset: i16,
    /// The bit that a block alone has for a key frame.
    is_key: bool,
    /// The bytes before its packet.
    used: u64,
}

impl BlockHead {
    /// `None` when the block is of another track than `track`.
    fn read(bytes: &[u8], track: u64) -> Result<Option<Self>, Error> {
        let Some((_, used)) = vint(bytes).filter(|(found, _)| *found == track) else {
            return Ok(None);
        };
        let Some([high, low, flags]) = bytes.get(used..used + 3) else {
            return Err(Error::Damaged);
        };
        // several packets in one block, which writers of Opus do not do
        if flags & 0x06 != 0 {
            return Err(Error::Unsupported);
        }
        Ok(Some(Self {
            offset: i16::from_be_bytes([*high, *low]),
            is_key: flags & 0x80 != 0,
            used: used as u64 + 3,
        }))
    }
}

/// Reads one track of a WebM file: VP8, VP9 or AV1 video, or Opus or Vorbis sound. Other tracks
/// are passed over.
///
/// ```no_run
/// use aurea_media::{Track, webm::Reader};
///
/// # fn f(file: Vec<u8>) -> Result<(), aurea_media::Error> {
/// let mut reader = Reader::new(file, Track::Video)?;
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
    track: u64,
    codec: Codec,
    size: (u32, u32),
    transfer: u8,
    /// Nanoseconds in a tick.
    scale: u64,
    duration: Option<Duration>,
    /// What the packets start with that is not played.
    delay: Duration,
    early: Duration,
    late: Duration,
    /// How long the last block shows, when told.
    length: Duration,
    first_cluster: u64,
    place: Place,
}

/// What a file tells of a track.
#[derive(Debug)]
struct Description {
    /// Its number, not 0.
    track: u64,
    codec: Codec,
    size: (u32, u32),
    transfer: u8,
    delay: Duration,
    /// Nanoseconds of a packet, 0 when not told.
    length: u64,
    /// The key it is encrypted with.
    key: Option<KeyId>,
}

impl Description {
    /// The `wanted` track in a codec read here that comes after `before` others.
    fn read(tracks: &[u8], wanted: Track, before: usize) -> Result<Option<Self>, Error> {
        let tracks = Children(tracks).filter(|(id, _)| *id == TRACK);
        let mut all = tracks.filter_map(|(_, track)| Self::read_one(track, wanted).transpose());
        all.nth(before).transpose()
    }

    /// `None` for a track that is no `wanted` one in a codec read here.
    fn read_one(track: &[u8], wanted: Track) -> Result<Option<Self>, Error> {
        let child = |wanted| Children(track).find(|(id, _)| *id == wanted);
        let number = |wanted| child(wanted).map_or(0, |(_, data)| uint(data));
        let name = child(CODEC).map(|(_, name)| name);
        let codec = match (wanted, name) {
            (Track::Video, Some(b"V_VP8")) => Codec::Vp8,
            (Track::Video, Some(b"V_VP9")) => Codec::Vp9,
            (Track::Video, Some(b"V_AV1")) => {
                // the oldest files have none
                let header = child(CODEC_PRIVATE).map(|(_, config)| av1::header(config));
                Codec::Av1(header.unwrap_or(Some(Vec::new())).ok_or(Error::Damaged)?)
            }
            (Track::Sound, Some(b"A_OPUS")) => {
                let head = child(CODEC_PRIVATE).ok_or(Error::Damaged)?;
                read_opus(head.1)?
            }
            (Track::Sound, Some(b"A_VORBIS")) => {
                let headers = child(CODEC_PRIVATE).ok_or(Error::Damaged)?;
                read_vorbis(headers.1).ok_or(Error::Damaged)?
            }
            (Track::Subtitles, Some(b"S_TEXT/UTF8" | b"S_TEXT/WEBVTT")) => {
                Codec::Subtitles(Format::Plain)
            }
            (Track::Subtitles, Some(b"D_WEBVTT/SUBTITLES" | b"D_WEBVTT/CAPTIONS")) => {
                Codec::Subtitles(Format::WebVtt)
            }
            _ => return Ok(None),
        };
        let video = child(VIDEO).map_or(&[][..], |(_, data)| data);
        let side = |wanted| {
            let side = Children(video).find(|(id, _)| *id == wanted);
            side.map_or(0, |(_, data)| u32::try_from(uint(data)).unwrap_or(0))
        };
        let about = Self {
            track: number(TRACK_NUMBER),
            codec,
            size: (side(WIDTH), side(HEIGHT)),
            transfer: read_transfer(video).unwrap_or(UNTOLD),
            delay: Duration::from_nanos(number(CODEC_DELAY)),
            length: number(DEFAULT_DURATION),
            key: child(ENCODINGS)
                .map(|(_, data)| read_key(data))
                .transpose()?,
        };
        Ok((about.track != 0).then_some(about))
    }
}

impl<S: Source> Reader<S> {
    /// Reads the file's description. [`Error::Unsupported`] when it has no such track.
    pub fn new(source: S, track: Track) -> Result<Self, Error> {
        Self::nth(source, track, 0)
    }

    /// Reads another track than the first of its kind. `index` counts those that
    /// [`Tracks::read`](crate::Tracks::read) lists.
    pub fn nth(source: S, track: Track, index: usize) -> Result<Self, Error> {
        let (mut reader, tracks) = Self::open(source)?;
        let about = Description::read(&tracks, track, index)?.ok_or(Error::Unsupported)?;
        // only a stream takes keys
        if about.key.is_some() {
            return Err(Error::NoKey);
        }
        reader.track = about.track;
        reader.codec = about.codec;
        reader.size = about.size;
        reader.transfer = about.transfer;
        reader.delay = about.delay;
        // the times in the file count it too
        reader.duration = reader.duration.map(|end| end.saturating_sub(about.delay));
        Ok(reader)
    }

    /// One without a track, and what the file tells of those it has.
    fn open(source: S) -> Result<(Self, Vec<u8>), Error> {
        let mut reader = Self {
            source,
            track: 0,
            codec: Codec::Vp8,
            size: (0, 0),
            transfer: UNTOLD,
            scale: 1_000_000,
            duration: None,
            delay: Duration::ZERO,
            early: Duration::ZERO,
            late: Duration::ZERO,
            length: Duration::ZERO,
            first_cluster: 0,
            place: Place { at: 0, cluster: 0 },
        };
        let first = reader.element(0)?.ok_or(Error::Damaged)?;
        if first.id != EBML {
            return Err(Error::Damaged);
        }
        let mut at = first.end()?;
        let mut length = None;
        let mut tracks = Vec::new();
        loop {
            let element = reader.element(at)?.ok_or(Error::Damaged)?;
            match element.id {
                SEGMENT => {
                    at = element.data;
                    continue;
                }
                CLUSTER => break,
                INFO => length = reader.read_info(element)?,
                TRACKS if tracks.is_empty() => tracks = reader.description(element)?,
                _ => {}
            }
            at = element.end()?;
        }
        reader.first_cluster = at;
        reader.place.at = at;
        reader.duration = length.and_then(|ticks| {
            #[allow(clippy::cast_precision_loss)]
            let seconds = ticks * reader.scale as f64 / 1e9;
            Duration::try_from_secs_f64(seconds).ok()
        });
        Ok((reader, tracks))
    }

    /// What the packets hold.
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// Width and height in pixels, as the file describes the track. 0 for sound.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// How the light of the pictures follows their samples, a `transfer_characteristics` code point
    /// of ITU-T H.273: 16 and 18 are HDR. 2 when the file does not tell.
    pub fn transfer(&self) -> u8 {
        self.transfer
    }

    /// How long the file plays, when it gives a duration.
    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    /// Reads the next packet into `packet`, and gives when it plays. `None` after the last one, or
    /// where the file is cut short.
    pub fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, Error> {
        packet.clear();
        let Some(block) = self.next_block()? else {
            return Ok(None);
        };
        if !load(&mut self.source, block.data, block.len, MAX_PACKET, packet)? {
            return Ok(None);
        }
        let time = self.time(block.time);
        self.early = self.delay.saturating_sub(time);
        self.late = Duration::ZERO;
        self.length = Duration::ZERO;
        if block.is_grouped {
            self.read_rest()?;
        }
        Ok(Some(time.saturating_sub(self.delay)))
    }

    /// How much of the last packet comes before the start of the file. It is decoded for what
    /// follows, not played.
    pub fn early(&self) -> Duration {
        self.early
    }

    /// How much of the end of the last packet is not played, as the last one of a file has it.
    pub fn late(&self) -> Duration {
        self.late
    }

    /// Goes to the last key frame at or before `time`, or to the first frame. The packets from
    /// there up to `time` have to be decoded, though not played. In sound each packet is a key
    /// frame.
    pub fn seek(&mut self, time: Duration) -> Result<(), Error> {
        let time = time.saturating_add(self.delay);
        let target = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX) / self.scale;
        for cluster in self.clusters_until(target)?.into_iter().rev() {
            if let Some(place) = self.last_key(cluster, target)? {
                self.place = place;
                return Ok(());
            }
        }
        self.place = Place {
            at: self.first_cluster,
            cluster: 0,
        };
        Ok(())
    }

    /// Goes where [`seek`](Self::seek) does when that is after the next packet, and stays when the
    /// packets from here lead to `time` as well. Gives whether it went.
    pub fn seek_ahead(&mut self, time: Duration) -> Result<bool, Error> {
        let was = self.place;
        let gone = self.seek(time);
        let is_ahead = gone.is_ok() && self.place.at > was.at;
        if !is_ahead {
            self.place = was;
        }
        gone.map(|()| is_ahead)
    }

    fn time(&self, ticks: u64) -> Duration {
        Duration::from_nanos(ticks.saturating_mul(self.scale))
    }

    /// The element at `at`, or `None` at the end of the file.
    fn element(&mut self, at: u64) -> Result<Option<Element>, Error> {
        let mut head = [0; 12];
        let len = self.source.read_at(at, &mut head)?;
        let Some((id, len, used)) = header(&head[..len]) else {
            // a header cut off by the end of the file ends it too
            return if len < head.len() {
                Ok(None)
            } else {
                Err(Error::Damaged)
            };
        };
        let data = at.checked_add(used as u64).ok_or(Error::Damaged)?;
        Ok(Some(Element { id, data, len }))
    }

    fn description(&mut self, element: Element) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        let len = element.len.ok_or(Error::Damaged)?;
        if load(
            &mut self.source,
            element.data,
            len,
            MAX_DESCRIPTION,
            &mut out,
        )? {
            Ok(out)
        } else {
            Err(Error::Damaged)
        }
    }

    /// Takes the file's tick, and gives its length in ticks.
    fn read_info(&mut self, element: Element) -> Result<Option<f64>, Error> {
        let info = self.description(element)?;
        let mut length = None;
        for (id, data) in Children(&info) {
            match id {
                TIMECODE_SCALE => self.scale = uint(data).max(1),
                DURATION => length = float(data),
                _ => {}
            }
        }
        Ok(length)
    }

    /// All cues of a track of text.
    pub(crate) fn read_subtitles(&mut self) -> Result<Subtitles, Error> {
        let Codec::Subtitles(format) = self.codec else {
            return Err(Error::Unsupported);
        };
        let mut cues = Vec::new();
        let mut packet = Vec::new();
        while let Some(start) = self.next_packet(&mut packet)? {
            let end = start.saturating_add(self.length);
            let texts = format.texts(&packet);
            cues.extend(texts.iter().filter_map(|text| text.cue(start..end)));
        }
        Ok(Subtitles::new(cues))
    }

    /// Reads what the group of the last block tells after it.
    fn read_rest(&mut self) -> Result<(), Error> {
        while let Some(element) = self.element(self.place.at)? {
            match element.id {
                DISCARD => self.late = read_late(self.read_uint(element)?, element.len),
                BLOCK_DURATION => {
                    let ticks = self.read_uint(element)?;
                    self.length = self.time(ticks);
                }
                SEGMENT | CLUSTER | BLOCK_GROUP | BLOCK | SIMPLE_BLOCK | TIMECODE => break,
                _ => {}
            }
            self.place.at = element.end()?;
        }
        Ok(())
    }

    /// The next block of the track, moving past it.
    fn next_block(&mut self) -> Result<Option<Block>, Error> {
        while let Some(element) = self.element(self.place.at)? {
            match element.id {
                SEGMENT | CLUSTER | BLOCK_GROUP => {
                    self.place.at = element.data;
                    continue;
                }
                TIMECODE => self.place.cluster = self.read_uint(element)?,
                BLOCK | SIMPLE_BLOCK => {
                    self.place.at = element.end()?;
                    if let Some(block) = self.block(element)? {
                        return Ok(Some(block));
                    }
                    continue;
                }
                _ => {}
            }
            self.place.at = element.end()?;
        }
        Ok(None)
    }

    fn read_uint(&mut self, element: Element) -> Result<u64, Error> {
        let mut bytes = [0; 8];
        let len = element.len.and_then(|len| usize::try_from(len).ok());
        let bytes = len
            .and_then(|len| bytes.get_mut(..len))
            .ok_or(Error::Damaged)?;
        self.source.read_at(element.data, bytes)?;
        Ok(uint(bytes))
    }

    /// The block in `element`, when it is of the track.
    fn block(&mut self, element: Element) -> Result<Option<Block>, Error> {
        let mut head = [0; 11];
        let read = self.source.read_at(element.data, &mut head)?;
        let len = element.len.ok_or(Error::Damaged)?;
        let Some(head) = BlockHead::read(&head[..read], self.track)? else {
            return Ok(None);
        };
        Ok(Some(Block {
            time: self.place.cluster.saturating_add_signed(head.offset.into()),
            is_grouped: element.id == BLOCK,
            data: element.data + head.used,
            len: len.checked_sub(head.used).ok_or(Error::Damaged)?,
        }))
    }

    /// Where each cluster starts that begins at or before `target`.
    fn clusters_until(&mut self, target: u64) -> Result<Vec<u64>, Error> {
        let mut out = Vec::new();
        let mut at = self.first_cluster;
        while let Some(element) = self.element(at)? {
            if element.id != CLUSTER {
                at = if element.id == BLOCK_GROUP {
                    element.data
                } else {
                    element.end()?
                };
                continue;
            }
            // its time comes first, or it counts as early
            if let Some(first) = self.element(element.data)?
                && first.id == TIMECODE
                && self.read_uint(first)? > target
            {
                break;
            }
            out.push(at);
            at = element.end().unwrap_or(element.data);
        }
        Ok(out)
    }

    /// The last key frame at or before `target` in the cluster at `at`.
    fn last_key(&mut self, at: u64, target: u64) -> Result<Option<Place>, Error> {
        let Some(cluster) = self.element(at)? else {
            return Ok(None);
        };
        self.place = Place {
            at: cluster.data,
            cluster: 0,
        };
        let end = cluster.end().unwrap_or(u64::MAX);
        let mut found = None;
        loop {
            let place = self.place;
            if place.at >= end {
                break;
            }
            match self.next_block()? {
                Some(block) if block.time <= target => {
                    let mut first = [0];
                    let read = self.source.read_at(block.data, &mut first)?;
                    if read == 1 && is_key(&self.codec, first[0]) {
                        found = Some(place);
                    }
                }
                _ => break,
            }
        }
        Ok(found)
    }
}

/// The nanoseconds told by `len` bytes with a sign. Less than 0 would be at the start.
fn read_late(value: u64, len: Option<u64>) -> Duration {
    let is_negative = len.is_some_and(|len| (1..=8).contains(&len) && value >> (len * 8 - 1) == 1);
    Duration::from_nanos(if is_negative { 0 } else { value })
}

/// Whether `source` starts as such a file does.
pub(crate) fn is_in(source: &mut impl Source) -> Result<bool, Error> {
    let mut head = [0; START.len()];
    source.read_at(0, &mut head)?;
    Ok(head == START)
}

/// Tells the tracks that [`Reader::nth`] counts from others.
pub(crate) fn labels(source: &mut impl Source, wanted: Track) -> Result<Vec<Label>, Error> {
    let (_, tracks) = Reader::open(source)?;
    let mut labels = Vec::new();
    for (id, track) in Children(&tracks) {
        // each alone
        if id == TRACK && Description::read_one(track, wanted)?.is_some() {
            labels.push(read_label(track));
        }
    }
    Ok(labels)
}

fn read_label(track: &[u8]) -> Label {
    let text = |wanted| {
        let found = Children(track).find(|(id, _)| *id == wanted);
        found.map(|(_, data)| String::from_utf8_lossy(data).trim_end_matches('\0').into())
    };
    let flag = Children(track).find(|(id, _)| *id == IS_DEFAULT);
    let language: Option<String> = text(LONG_LANGUAGE).or_else(|| text(LANGUAGE));
    Label {
        name: text(NAME).unwrap_or_default(),
        // English when it is not there
        language: Some(language.unwrap_or_else(|| "eng".into())).filter(|name| name != "und"),
        is_default: flag.is_none_or(|(_, data)| uint(data) != 0),
    }
}

/// Whether the packet of `codec` that starts with `first` holds a key frame.
fn is_key(codec: &Codec, first: u8) -> bool {
    match codec {
        Codec::Vp8 => first & 1 == 0,
        // no frame shown again, and no frame predicted from others; profile 3 has a bit more
        Codec::Vp9 if first >> 4 & 3 == 3 => first & 0b110 == 0,
        Codec::Vp9 => first & 0b1100 == 0,
        Codec::Av1(_) => av1::is_key(first),
        _ => true,
    }
}

/// The elements in the data of another, up to the first damaged one.
struct Children<'a>(&'a [u8]);

impl<'a> Iterator for Children<'a> {
    type Item = (u32, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, len, used) = header(self.0)?;
        let rest = &self.0[used..];
        let (data, rest) = rest.split_at_checked(usize::try_from(len?).ok()?)?;
        self.0 = rest;
        Some((id, data))
    }
}

/// An element's identity, its length when the file gives one, and the bytes they took.
fn header(bytes: &[u8]) -> Option<(u32, Option<u64>, usize)> {
    let id_len = bytes.first()?.leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    // the marker bit stays part of an identity
    let id = bytes.get(..id_len)?;
    let id = id.iter().fold(0, |id, byte| id << 8 | u32::from(*byte));
    let (len, len_used) = vint(&bytes[id_len..])?;
    let open = (1 << (7 * len_used)) - 1;
    Some((id, (len != open).then_some(len), id_len + len_used))
}

/// A number whose first byte encodes its length, and that length.
fn vint(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let len = first.leading_zeros() as usize + 1;
    let rest = bytes.get(1..len)?;
    // no byte holds more than eight zeros, and nine bytes are too many
    let value = u64::from(first) & (0xFF >> len.min(8));
    (len <= 8).then(|| (rest.iter().fold(value, |v, b| v << 8 | u64::from(*b)), len))
}

/// Reads the three headers of Vorbis: how many follow the first, the lengths of two, and all.
fn read_vorbis(bytes: &[u8]) -> Option<Codec> {
    let mut rest = bytes.strip_prefix(&[2])?;
    let mut lens = [0; 2];
    for len in &mut lens {
        // bytes of 255 up to a smaller one
        let count = rest.iter().position(|byte| *byte != 255)? + 1;
        let (parts, after) = rest.split_at(count);
        *len = parts.iter().map(|byte| usize::from(*byte)).sum();
        rest = after;
    }
    let (info, rest) = rest.split_at_checked(lens[0])?;
    let setup = rest.get(lens[1]..)?;
    Some(Codec::Vorbis {
        info: info.to_vec(),
        setup: setup.to_vec(),
    })
}

/// The transfer that a picture's description tells.
fn read_transfer(video: &[u8]) -> Option<u8> {
    let child = |data, wanted| Children(data).find(|(id, _)| *id == wanted);
    let (_, colours) = child(video, COLOUR)?;
    let (_, transfer) = child(colours, TRANSFER)?;
    u8::try_from(uint(transfer)).ok()
}

/// The key in the encodings of a track. Others than encryption are not read.
fn read_key(encodings: &[u8]) -> Result<KeyId, Error> {
    let child = |data, wanted| Children(data).find(|(id, _)| *id == wanted);
    let key = child(encodings, ENCODING)
        .and_then(|(_, encoding)| child(encoding, ENCRYPTION))
        .and_then(|(_, encryption)| child(encryption, KEY));
    key.and_then(|(_, id)| id.try_into().ok())
        .ok_or(Error::Unsupported)
}

fn uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |v, byte| v << 8 | u64::from(*byte))
}

fn float(bytes: &[u8]) -> Option<f64> {
    if let Ok(four) = bytes.try_into() {
        Some(f32::from_be_bytes(four).into())
    } else {
        bytes.try_into().ok().map(f64::from_be_bytes)
    }
}
