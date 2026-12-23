//! MP4: the video packets of a file and when each shows. The description is read at once, the
//! packets as they play.

mod boxes;
mod samples;

use alloc::vec::Vec;
use core::time::Duration;

use crate::source::{MAX_PACKET, Source, load};
use crate::{Error, h264};
use boxes::{Boxes, HEADER, entries, find, find_in, header, u16_at, u32_at, u64_at};
use samples::{Sample, Samples};

/// The most the description of a file may take: a day of video stays below.
const MAX_DESCRIPTION: u64 = 64 << 20;

/// What the packets of a track hold.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Codec {
    /// H.264, its units cut out by the [`Config`](h264::Config).
    H264(h264::Config),
}

/// Reads the first H.264 track of an MP4 file. Other tracks, sound among them, are passed over.
/// Files in fragments are [`Error::Unsupported`].
///
/// ```no_run
/// use aurea_video::mp4::{Codec, Reader};
///
/// # fn decode(units: &[&[u8]]) {}
/// # fn f(file: Vec<u8>) -> Result<(), aurea_video::Error> {
/// let mut reader = Reader::new(file)?;
/// let Codec::H264(config) = reader.codec().clone() else {
///     return Err(aurea_video::Error::Unsupported);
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
    duration: Option<Duration>,
    samples: Samples,
    next: usize,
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
    /// Reads the file's description. [`Error::Unsupported`] when it has no H.264 track.
    pub fn new(mut source: S) -> Result<Self, Error> {
        let movie = read_movie(&mut source)?;
        let rate = find(&movie, b"mvhd").and_then(read_rate);
        for (name, track) in Boxes(&movie) {
            if name != *b"trak" {
                continue;
            }
            let Some((codec, size)) = read_codec(track)? else {
                continue;
            };
            if find(&movie, b"mvex").is_some() {
                return Err(Error::Unsupported);
            }
            let media = find_in(track, &[b"mdia", b"mdhd"]).and_then(read_rate);
            let (ticks, length) = media.ok_or(Error::Damaged)?;
            let edits = find_in(track, &[b"edts", b"elst"]);
            let edit = match edits {
                Some(edits) => read_edits(edits)?,
                None => Edit::default(),
            };
            let (movie_ticks, _) = rate.unwrap_or((ticks, None));
            let table = find_in(track, &[b"mdia", b"minf", b"stbl"]).ok_or(Error::Damaged)?;
            return Ok(Self {
                source,
                codec,
                size,
                quarter_turns: find(track, b"tkhd").and_then(read_turns).unwrap_or(0),
                duration: match edit.length {
                    Some(length) => Some(span(length, movie_ticks)),
                    None => length.map(|length| span(length, ticks)),
                },
                samples: Samples::read(table)?,
                next: 0,
                clock: Clock {
                    rate: ticks,
                    start: edit.start,
                    delay: span(edit.delay, movie_ticks),
                },
            });
        }
        Err(Error::Unsupported)
    }

    /// What the packets hold.
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// Width and height in pixels, as the file describes the track.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// How often to turn the pictures by 90 degrees clockwise to show them, 0 to 3. Phones store
    /// upright video lying on its side.
    pub fn quarter_turns(&self) -> u8 {
        self.quarter_turns
    }

    /// How long the file plays, when it gives a duration.
    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    /// Reads the next packet into `packet`, and gives when it shows. `None` after the last one, or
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
        Ok(Some(self.clock.time(time)))
    }

    /// The earliest time among the packets not read yet, `None` when all are.
    pub fn earliest(&self) -> Option<Duration> {
        let next = self.samples.all.get(self.next)?;
        Some(self.clock.time(next.earliest))
    }

    /// Goes to the last key frame at or before `time`, or to the first frame. The packets from
    /// there up to `time` have to be decoded, though not shown.
    pub fn seek(&mut self, time: Duration) {
        self.next = self.samples.key_before(self.clock.tick(time));
    }
}

/// The data of `moov`, wherever in the file it is.
fn read_movie(source: &mut impl Source) -> Result<Vec<u8>, Error> {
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
            let mut movie = Vec::new();
            let start = at.saturating_add(used as u64);
            let whole = load(
                source,
                start,
                len - used as u64,
                MAX_DESCRIPTION,
                &mut movie,
            )?;
            return if whole {
                Ok(movie)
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

/// The codec and size of a track, `None` for one this crate does not read.
fn read_codec(track: &[u8]) -> Result<Option<(Codec, Size)>, Error> {
    /// The fields of a picture's description, before the boxes in it.
    const FIELDS: usize = 78;
    let Some(kinds) = find_in(track, &[b"mdia", b"minf", b"stbl", b"stsd"]) else {
        return Ok(None);
    };
    for (name, data) in Boxes(kinds.get(8..).unwrap_or(&[])) {
        if !matches!(&name, b"avc1" | b"avc3") {
            continue;
        }
        let inner = data.get(FIELDS..).ok_or(Error::Damaged)?;
        let record = find(inner, b"avcC").ok_or(Error::Damaged)?;
        let side = |at| u16_at(data, at).map_or(0, u32::from);
        let codec = Codec::H264(h264::Config::read(record)?);
        return Ok(Some((codec, (side(24), side(26)))));
    }
    Ok(None)
}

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

    /// Six packets of 1 to 6 bytes in chunks of 4 and 2, 100 ms apart and each byte its number.
    /// The second and third, and the fifth and sixth, show in the other order, and the fourth is a
    /// key frame. The track starts at 100 ms.
    fn file() -> Vec<u8> {
        let kind = boxed(b"ftyp", &[b"isom", &[0; 4]]);
        let packets: Vec<u8> = (1..=6).flat_map(|n| vec![n; usize::from(n)]).collect();
        let start = u32::try_from(kind.len() + 8).expect("a small file");
        let mut fields = [0; 78];
        (fields[25], fields[27]) = (64, 48);
        let record = boxed(b"avcC", &[&[1, 66, 0, 30, 0xFF, 0xE0, 0]]);
        let table = boxed(
            b"stbl",
            &[
                &boxed(
                    b"stsd",
                    &[&numbers(&[0, 1]), &boxed(b"avc1", &[&fields, &record])],
                ),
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
        let mut reader = Reader::new(file()).expect("a file");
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
        let mut reader = Reader::new(file()).expect("a file");
        let mut packet = Vec::new();
        let earliest = [0, 100, 100, 300, 400, 400].map(|ms| Some(Duration::from_millis(ms)));
        for time in earliest {
            assert_eq!(reader.earliest(), time);
            reader.next_packet(&mut packet).expect("read");
        }
    }

    #[test]
    fn a_seek_goes_to_the_key_frame_before() {
        let mut reader = Reader::new(file()).expect("a file");
        for (ms, first) in [(299, 1), (300, 4), (9000, 4), (0, 1)] {
            reader.seek(Duration::from_millis(ms));
            assert_eq!(rest(&mut reader)[0].0, first, "at {ms} ms");
        }
    }

    #[test]
    fn a_file_cut_anywhere_is_an_error_or_ends_early() {
        let file = file();
        for len in 0..file.len() {
            assert!(Reader::new(file[..len].to_vec()).is_err(), "{len} bytes");
        }
    }
}
