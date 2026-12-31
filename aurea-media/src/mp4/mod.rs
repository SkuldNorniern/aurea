//! MP4: the packets of a track and when each plays. The description is read at once, the packets as
//! they play.

pub(crate) mod boxes;
mod codec;
mod fragments;
#[cfg(feature = "std")]
mod index;
mod samples;
mod seal;
mod stream;

use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use crate::source::{MAX_PACKET, Source, load};
use crate::{Codec, Error, Label, Track, UNTOLD};
use boxes::{Boxes, HEADER, entries, find, find_in, header, u16_at, u32_at, u64_at};
use fragments::{Fragments, told_length};
use samples::{Sample, Samples};
use seal::Lock;

#[cfg(feature = "std")]
pub(crate) use index::read_index;
pub(crate) use stream::Stream;

/// The most the description of a file may take: a day of video stays below.
const MAX_DESCRIPTION: u64 = 64 << 20;

/// Reads one track of an MP4 file: H.264, H.265, VP9 or AV1 video, or AAC or Opus sound.
/// Other tracks are passed over.
/// Files in fragments are read a fragment at a time.
///
/// ```no_run
/// use aurea_media::{Codec, Track, mp4::Reader};
///
/// # fn decode(units: &[&[u8]]) {}
/// # fn f(file: Vec<u8>) -> Result<(), aurea_media::Error> {
/// let mut reader = Reader::new(file, Track::Video)?;
/// let Codec::H264(config) = reader.codec().clone() else {
///     return Err(aurea_media::Error::Unsupported);
/// };
/// let mut packet = Vec::new();
/// while let Some(time) = reader.next_packet(&mut packet)? {
///     let units: Vec<_> = config.units(&packet).collect();
///     println!("{time:?}: {} units", units.len());
///     decode(&units);
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Reader<S> {
    source: S,
    codec: Codec,
    size: Size,
    quarter_turns: u8,
    transfer: u8,
    duration: Option<Duration>,
    /// Those of the fragment being read, in a file that has some.
    samples: Samples,
    fragments: Option<Fragments>,
    next: usize,
    early: Duration,
    clock: Clock,
}

/// From the ticks of a track to the time in the file.
#[derive(Clone, Copy, Debug)]
struct Clock {
    /// Ticks in a second.
    rate: u32,
    /// The tick shown at the start.
    start: i64,
    /// What passes before that.
    delay: Duration,
}

impl Clock {
    fn time(&self, tick: i64) -> Duration {
        let ticks = u64::try_from(tick.saturating_sub(self.start)).unwrap_or(0);
        self.delay.saturating_add(span(ticks, self.rate))
    }

    /// How much of what starts at `tick` comes before the start.
    fn early(&self, tick: i64) -> Duration {
        let ticks = u64::try_from(self.start.saturating_sub(tick)).unwrap_or(0);
        span(ticks, self.rate)
    }

    /// The nanosecond `tick` is at, before 0 for what comes before the start.
    fn nanos(&self, tick: i64) -> i64 {
        let ticks = i128::from(tick) - i128::from(self.start);
        let nanos = ticks * 1_000_000_000 / i128::from(self.rate);
        let delay = i64::try_from(self.delay.as_nanos()).unwrap_or(i64::MAX);
        i64::try_from(nanos)
            .unwrap_or(i64::MAX)
            .saturating_add(delay)
    }

    fn tick(&self, time: Duration) -> i64 {
        let time = time.saturating_sub(self.delay);
        let ticks = time.as_nanos().saturating_mul(self.rate.into()) / 1_000_000_000;
        i64::try_from(ticks)
            .unwrap_or(i64::MAX)
            .saturating_add(self.start)
    }
}

/// `ticks`, of which a second has `rate`, not 0.
fn span(ticks: u64, rate: u32) -> Duration {
    let rest = ticks % u64::from(rate) * 1_000_000_000 / u64::from(rate);
    Duration::from_secs(ticks / u64::from(rate)).saturating_add(Duration::from_nanos(rest))
}

impl<S: Source> Reader<S> {
    /// Reads the file's description. [`Error::Unsupported`] when it has no such track.
    pub fn new(source: S, wanted: Track) -> Result<Self, Error> {
        Self::nth(source, wanted, 0)
    }

    /// Reads another track than the first of its kind. `index` counts those that
    /// [`Tracks::read`](crate::Tracks::read) lists.
    pub fn nth(mut source: S, wanted: Track, index: usize) -> Result<Self, Error> {
        let mut before = index;
        let movie = read_movie(&mut source)?;
        let rate = find(&movie.data, b"mvhd").and_then(read_rate);
        let rate = rate.map(|(rate, _)| rate);
        for (name, track) in Boxes(&movie.data) {
            if name != *b"trak" {
                continue;
            }
            let Some(about) = Description::read(track, wanted, rate)? else {
                continue;
            };
            if before > 0 {
                before -= 1;
                continue;
            }
            // only a stream takes keys
            if Lock::read_all(track, wanted)?.iter().any(Option::is_some) {
                return Err(Error::NoKey);
            }
            let Description { clock, length, .. } = about;
            let (ticks, movie_ticks) = (clock.rate, about.movie_rate);
            let table = find_in(track, &[b"mdia", b"minf", b"stbl"]).ok_or(Error::Damaged)?;
            let samples = Samples::read(table)?;
            let mut fragments = Fragments::read(&mut source, &movie, track, ticks, &samples)?;
            let duration = match (&mut fragments, about.plays) {
                // the other lengths are without the fragments
                (Some(fragments), _) => Some(match told_length(&movie.data) {
                    Some(length) => span(length, movie_ticks),
                    None => clock.time(fragments.end(&mut source)?),
                }),
                (None, Some(length)) => Some(span(length, movie_ticks)),
                (None, None) => length.map(|length| span(length, ticks)),
            };
            let mut reader = Self {
                source,
                codec: about.codec,
                size: about.size,
                quarter_turns: about.quarter_turns,
                transfer: about.transfer,
                duration,
                samples,
                fragments,
                next: 0,
                early: Duration::ZERO,
                clock,
            };
            reader.refill()?;
            return Ok(reader);
        }
        Err(Error::Unsupported)
    }

    /// What the packets hold.
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// Width and height in pixels, as the file describes the track. 0 for sound.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// How often to turn the pictures by 90 degrees clockwise to show them, 0 to 3. Phones store
    /// upright video lying on its side.
    pub fn quarter_turns(&self) -> u8 {
        self.quarter_turns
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
    ///
    /// Packets come in the order to decode, which need not be the one they show in. A picture can
    /// be shown once its time is before [`earliest`](Self::earliest).
    pub fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, Error> {
        packet.clear();
        let Some(&Sample { at, time, len, .. }) = self.samples.all.get(self.next) else {
            return Ok(None);
        };
        if !load(&mut self.source, at, len.into(), MAX_PACKET, packet)? {
            packet.clear();
            self.next = self.samples.all.len();
            return Ok(None);
        }
        self.next += 1;
        self.early = self.clock.early(time);
        self.refill()?;
        Ok(Some(self.clock.time(time)))
    }

    /// Goes to the next fragment when all packets of this one are read.
    fn refill(&mut self) -> Result<(), Error> {
        if self.next == self.samples.all.len()
            && let Some(fragments) = &mut self.fragments
            && let Some(samples) = fragments.next(&mut self.source)?
        {
            (self.samples, self.next) = (samples, 0);
        }
        Ok(())
    }

    /// How much of the last packet comes before the start of the file. In sound, it is decoded for
    /// what follows and not played.
    pub fn early(&self) -> Duration {
        self.early
    }

    /// The earliest time among the packets not read yet, `None` when all are.
    pub fn earliest(&self) -> Option<Duration> {
        let next = self.samples.all.get(self.next)?;
        Some(self.clock.time(next.earliest))
    }

    /// Goes to the last key frame at or before `time`, or to the first frame. The packets from
    /// there up to `time` have to be decoded, though not played. In sound each packet is a key
    /// frame, but it goes to the one before: a decoder of AAC gives the start of a packet only
    /// after that.
    pub fn seek(&mut self, time: Duration) -> Result<(), Error> {
        let tick = self.clock.tick(time);
        if let Some(fragments) = &mut self.fragments {
            (self.samples, self.next) = fragments.seek(&mut self.source, tick)?;
        } else {
            self.next = self.samples.key_before(tick);
        }
        if matches!(self.codec, Codec::Aac(_) | Codec::Opus { .. }) {
            self.next = self.next.saturating_sub(1);
        }
        self.refill()
    }

    /// Goes where [`seek`](Self::seek) does when that is after the next packet, and stays when the
    /// packets from here lead to `time` as well. Gives whether it went. A file in fragments always
    /// does.
    pub fn seek_ahead(&mut self, time: Duration) -> Result<bool, Error> {
        let was = self.next;
        self.seek(time)?;
        let is_ahead = self.fragments.is_some() || self.next > was;
        if !is_ahead {
            self.next = was;
        }
        Ok(is_ahead)
    }
}

/// Tells the tracks that [`Reader::nth`] counts from others.
pub(crate) fn labels(source: &mut impl Source, wanted: Track) -> Result<Vec<Label>, Error> {
    let movie = read_movie(source)?;
    let mut labels = Vec::new();
    for (_, track) in Boxes(&movie.data).filter(|(name, _)| name == b"trak") {
        if codec::read(track, wanted)?.is_some() {
            labels.push(read_label(track));
        }
    }
    Ok(labels)
}

fn read_label(track: &[u8]) -> Label {
    /// What most writers put where the name goes.
    const HANDLER: &str = "Handler";
    let media = find(track, b"mdia").unwrap_or_default();
    let code = find(media, b"mdhd").and_then(|data| {
        let at = if data.first() == Some(&1) { 32 } else { 20 };
        read_language(u16_at(data, at)?)
    });
    let long = find(media, b"elng").and_then(|data| data.get(4..));
    let name = find_in(track, &[b"udta", b"name"]);
    let handler = find(media, b"hdlr").and_then(|data| data.get(24..));
    let handler = handler
        .map(read_text)
        .filter(|name| !name.ends_with(HANDLER));
    let flags = find(track, b"tkhd").and_then(|data| u32_at(data, 0));
    Label {
        name: name.map(read_text).or(handler).unwrap_or_default(),
        language: long.map(read_text).or(code),
        // the lowest bit is for one that is on
        is_default: flags.is_some_and(|flags| flags & 1 == 1),
    }
}

/// The text up to a zero.
fn read_text(bytes: &[u8]) -> String {
    let text = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    String::from_utf8_lossy(text).trim().into()
}

/// Three letters of five bits each. `None` for the code of one that is not told.
fn read_language(code: u16) -> Option<String> {
    let letter =
        |shift: u16| u8::try_from(code >> shift & 0x1F).map_or('?', |at| char::from(at + 0x60));
    let language: String = [10, 5, 0].map(letter).iter().collect();
    let is_told = language.bytes().all(|letter| letter.is_ascii_lowercase()) && language != "und";
    is_told.then_some(language)
}

/// What a file tells of a track, but for its packets.
struct Description {
    codec: Codec,
    size: Size,
    quarter_turns: u8,
    transfer: u8,
    clock: Clock,
    /// The ticks of the file in a second.
    movie_rate: u32,
    /// Its length in its ticks.
    length: Option<u64>,
    /// How long it plays, in ticks of the file.
    plays: Option<u64>,
}

impl Description {
    /// `None` when `track` is no `wanted` one in a codec read here.
    fn read(track: &[u8], wanted: Track, movie_rate: Option<u32>) -> Result<Option<Self>, Error> {
        let Some((codec, size)) = codec::read(track, wanted)? else {
            return Ok(None);
        };
        let media = find_in(track, &[b"mdia", b"mdhd"]).and_then(read_rate);
        let (rate, length) = media.ok_or(Error::Damaged)?;
        let edit = match find_in(track, &[b"edts", b"elst"]) {
            Some(edits) => read_edits(edits)?,
            None => Edit::default(),
        };
        let movie_rate = movie_rate.unwrap_or(rate);
        Ok(Some(Self {
            codec,
            size,
            transfer: codec::read_transfer(track).unwrap_or(UNTOLD),
            quarter_turns: find(track, b"tkhd").and_then(read_turns).unwrap_or(0),
            clock: Clock {
                rate,
                start: edit.start,
                delay: span(edit.delay, movie_rate),
            },
            movie_rate,
            length,
            plays: edit.length,
        }))
    }
}

/// The description of a file.
struct Movie {
    data: Vec<u8>,
    /// Where in the file it ends.
    end: u64,
}

/// Reads the `moov`, wherever in the file it is.
fn read_movie(source: &mut impl Source) -> Result<Movie, Error> {
    let mut at = 0_u64;
    loop {
        let mut head = [0; HEADER];
        let read = source.read_at(at, &mut head)?;
        let (name, used, len) = header(&head[..read]).ok_or(Error::Damaged)?;
        // something else altogether
        let starts = [b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide"];
        if at == 0 && !starts.contains(&&name) {
            return Err(Error::Damaged);
        }
        let len = len.ok_or(Error::Damaged)?;
        if name == *b"moov" {
            let mut data = Vec::new();
            let start = at.saturating_add(used as u64);
            let whole = load(source, start, len - used as u64, MAX_DESCRIPTION, &mut data)?;
            let end = at.saturating_add(len);
            return if whole {
                Ok(Movie { data, end })
            } else {
                Err(Error::Damaged)
            };
        }
        at = at.checked_add(len).ok_or(Error::Damaged)?;
    }
}

/// Ticks in a second and the length in ticks, of an `mvhd` or `mdhd`.
fn read_rate(data: &[u8]) -> Option<(u32, Option<u64>)> {
    let (rate, length) = if *data.first()? == 1 {
        let length = u64_at(data, 24)?;
        (u32_at(data, 20)?, (length != u64::MAX).then_some(length))
    } else {
        let length = u32_at(data, 16)?;
        (
            u32_at(data, 12)?,
            (length != u32::MAX).then_some(length.into()),
        )
    };
    // a length of 0 is one not known
    (rate > 0).then_some((rate, length.filter(|&length| length > 0)))
}

/// The quarter turns of a `tkhd`, `None` when its matrix is something else.
fn read_turns(data: &[u8]) -> Option<u8> {
    let matrix: usize = if *data.first()? == 1 { 52 } else { 40 };
    let sign = |at: usize| Some(u32_at(data, matrix + at * 4)?.cast_signed().signum());
    match (sign(0)?, sign(1)?, sign(3)?, sign(4)?) {
        (1, 0, 0, 1) => Some(0),
        (0, 1, -1, 0) => Some(1),
        (-1, 0, 0, -1) => Some(2),
        (0, -1, 1, 0) => Some(3),
        _ => None,
    }
}

/// Width and height in pixels.
type Size = (u32, u32);

/// The part of a track that plays. More than one is played as one.
#[derive(Clone, Copy, Debug, Default)]
struct Edit {
    /// The tick of the track it starts at.
    start: i64,
    /// What passes before, in ticks of the file.
    delay: u64,
    /// How long it plays with the delay, in ticks of the file.
    length: Option<u64>,
}

fn read_edits(data: &[u8]) -> Result<Edit, Error> {
    let mut edits = Vec::new();
    if data.first() == Some(&1) {
        let entries: &[[u8; 20]] = entries(data, 4)?;
        edits.extend(entries.iter().filter_map(|entry| {
            let start = u64_at(entry, 8)?.cast_signed();
            Some((u64_at(entry, 0)?, start))
        }));
    } else {
        let entries: &[[u8; 12]] = entries(data, 4)?;
        edits.extend(entries.iter().filter_map(|entry| {
            let start = u32_at(entry, 4)?.cast_signed();
            Some((u32_at(entry, 0)?.into(), start.into()))
        }));
    }
    let mut out = Edit::default();
    let mut length = 0_u64;
    let mut started = false;
    for (len, start) in edits {
        length = length.saturating_add(len);
        if started {
            continue;
        }
        // one without a start is a wait
        if start < 0 {
            out.delay = length;
        } else {
            out.start = start;
            started = true;
        }
    }
    out.length = Some(length).filter(|&length| length > 0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const SECOND: u32 = 1000;

    fn numbers(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let data = parts.concat();
        let len = u32::try_from(data.len() + 8).expect("a small box");
        [&len.to_be_bytes()[..], name, &data].concat()
    }

    /// What the packets of a track are.
    fn picture() -> Vec<u8> {
        let mut fields = [0; 78];
        (fields[25], fields[27]) = (64, 48);
        let record = boxed(b"avcC", &[&[1, 66, 0, 30, 0xFF, 0xE0, 0]]);
        let entry = boxed(b"avc1", &[&fields, &record]);
        boxed(b"stsd", &[&numbers(&[0, 1]), &entry])
    }

    /// Six packets of 1 to 6 bytes in chunks of 4 and 2, 100 ms apart and each byte its number.
    /// The second and third, and the fifth and sixth, show in the other order, and the fourth is a
    /// key frame. The track starts at 100 ms.
    fn file() -> Vec<u8> {
        let kind = boxed(b"ftyp", &[b"isom", &[0; 4]]);
        let packets: Vec<u8> = (1..=6).flat_map(|n| vec![n; usize::from(n)]).collect();
        let start = u32::try_from(kind.len() + 8).expect("a small file");
        let table = boxed(
            b"stbl",
            &[
                &picture(),
                &boxed(b"stsz", &[&numbers(&[0, 0, 6, 1, 2, 3, 4, 5, 6])]),
                &boxed(b"stsc", &[&numbers(&[0, 2, 1, 4, 1, 2, 2, 1])]),
                &boxed(b"stco", &[&numbers(&[0, 2, start, start + 10])]),
                &boxed(b"stts", &[&numbers(&[0, 1, 6, 100])]),
                &boxed(
                    b"ctts",
                    &[&numbers(&[
                        0, 6, 1, 100, 1, 200, 1, 0, 1, 100, 1, 200, 1, 0,
                    ])],
                ),
                &boxed(b"stss", &[&numbers(&[0, 2, 1, 4])]),
            ],
        );
        let rate = numbers(&[0, 0, 0, SECOND, 600]);
        let media = boxed(
            b"mdia",
            &[&boxed(b"mdhd", &[&rate]), &boxed(b"minf", &[&table])],
        );
        let edits = boxed(
            b"edts",
            &[&boxed(b"elst", &[&numbers(&[0, 1, 600, 100, 0x1_0000])])],
        );
        let movie = boxed(
            b"moov",
            &[
                &boxed(b"mvhd", &[&rate]),
                &boxed(b"trak", &[&boxed(b"mdia", &[])]),
                &boxed(b"trak", &[&edits, &media]),
            ],
        );
        [kind, boxed(b"mdat", &[&packets]), movie].concat()
    }

    /// The packets of [`file`] in two fragments of three, without a table of them.
    pub(super) fn fragments() -> Vec<u8> {
        let head = numbers(&[0, 0, 0, 7]);
        let rate = numbers(&[0, 0, 0, SECOND, 0]);
        let none = numbers(&[0, 0]);
        let table = boxed(
            b"stbl",
            &[
                &picture(),
                &boxed(b"stsz", &[&none, &[0; 4]]),
                &boxed(b"stsc", &[&none]),
                &boxed(b"stco", &[&none]),
                &boxed(b"stts", &[&none]),
            ],
        );
        let edits = numbers(&[0, 1, 0, 100, 0x1_0000]);
        let track = [
            boxed(b"tkhd", &[&head]),
            boxed(b"edts", &[&boxed(b"elst", &[&edits])]),
            boxed(
                b"mdia",
                &[&boxed(b"mdhd", &[&rate]), &boxed(b"minf", &[&table])],
            ),
        ];
        // each packet is 100 ms long and needs others
        let defaults = boxed(b"trex", &[&numbers(&[0, 7, 1, 100, 0, 0x1_0000])]);
        let mut file = boxed(
            b"moov",
            &[
                &boxed(b"mvhd", &[&rate]),
                &boxed(b"trak", &[&track.concat()]),
                &boxed(b"mvex", &[&defaults]),
            ],
        );
        for (first, time) in [(1, 0), (4, 300)] {
            // from the start of its `moof`, whose length is 96
            let mut run = vec![0xA05, 3, 104, 0];
            run.extend([first, 100, first + 1, 200, first + 2, 0]);
            let traf = [
                boxed(b"tfhd", &[&numbers(&[0x2_0000, 7])]),
                boxed(b"tfdt", &[&numbers(&[0, time])]),
                boxed(b"trun", &[&numbers(&run)]),
            ];
            let table = boxed(b"moof", &[&boxed(b"traf", &[&traf.concat()])]);
            assert_eq!(table.len(), 96);
            let packets = (first..first + 3).flat_map(|n| vec![n.to_be_bytes()[3]; n as usize]);
            file.extend(table);
            file.extend(boxed(b"mdat", &[&packets.collect::<Vec<_>>()]));
        }
        file
    }

    /// The number of each packet left, and when it shows in ms.
    fn rest(reader: &mut Reader<Vec<u8>>) -> Vec<(u8, u128)> {
        let mut packet = Vec::new();
        let mut out = Vec::new();
        while let Some(time) = reader.next_packet(&mut packet).expect("read") {
            let number = packet[0];
            assert_eq!(packet, vec![number; usize::from(number)]);
            out.push((number, time.as_millis()));
        }
        out
    }

    #[test]
    fn packets_come_in_decoding_order_with_the_time_each_shows() {
        let mut reader = Reader::new(file(), Track::Video).expect("a file");
        assert_eq!(reader.size(), (64, 48));
        assert_eq!(reader.duration(), Some(Duration::from_millis(600)));
        let times = [(1, 0), (2, 200), (3, 100), (4, 300), (5, 500), (6, 400)];
        assert_eq!(rest(&mut reader), times);
        assert_eq!(reader.earliest(), None);
    }

    #[test]
    fn the_matrix_of_a_track_gives_its_quarter_turns() {
        const ONE: u32 = 0x1_0000;
        let minus = ONE.wrapping_neg();
        let turned = [
            [ONE, 0, 0, ONE],
            [0, ONE, minus, 0],
            [minus, 0, 0, minus],
            [0, minus, ONE, 0],
        ];
        for (turns, [a, b, c, d]) in (0..).zip(turned) {
            for (version, before) in [(0, 9), (1, 12)] {
                let mut fields = vec![0; before];
                fields.extend([a, b, 0, c, d, 0, 0, 0, 1 << 30]);
                let data = [numbers(&[version << 24]), numbers(&fields)].concat();
                assert_eq!(read_turns(&data), Some(turns));
            }
        }
    }

    #[test]
    fn earliest_waits_for_a_picture_that_shows_before_one_decoded() {
        let mut reader = Reader::new(file(), Track::Video).expect("a file");
        let mut packet = Vec::new();
        let earliest = [0, 100, 100, 300, 400, 400].map(|ms| Some(Duration::from_millis(ms)));
        for time in earliest {
            assert_eq!(reader.earliest(), time);
            reader.next_packet(&mut packet).expect("read");
        }
    }

    #[test]
    fn a_seek_goes_to_the_key_frame_before() {
        let mut reader = Reader::new(file(), Track::Video).expect("a file");
        for (ms, first) in [(299, 1), (300, 4), (9000, 4), (0, 1)] {
            reader.seek(Duration::from_millis(ms)).expect("read");
            assert_eq!(rest(&mut reader)[0].0, first, "at {ms} ms");
        }
    }

    #[test]
    fn fragments_give_the_packets_of_a_plain_file() {
        let mut plain = Reader::new(file(), Track::Video).expect("a file");
        let mut reader = Reader::new(fragments(), Track::Video).expect("a file in fragments");
        assert_eq!(reader.duration(), Some(Duration::from_millis(500)));
        assert_eq!(rest(&mut reader), rest(&mut plain));
        for ms in [299, 300, 9000, 0] {
            let time = Duration::from_millis(ms);
            plain.seek(time).expect("read");
            reader.seek(time).expect("read");
            assert_eq!(rest(&mut reader), rest(&mut plain), "at {ms} ms");
        }
    }

    #[test]
    fn a_file_cut_anywhere_is_an_error_or_ends_early() {
        let file = file();
        for len in 0..file.len() {
            assert!(
                Reader::new(file[..len].to_vec(), Track::Video).is_err(),
                "{len} bytes"
            );
        }
    }
}
