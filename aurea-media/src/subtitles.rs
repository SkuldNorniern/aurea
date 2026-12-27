//! Subtitles: the text shown over a picture, from WebVTT, SubRip and TTML files or from a track of
//! a media file.

mod ttml;

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use crate::mp4::boxes::{Boxes, find};
use crate::source::Source;
use crate::{Codec, Error, Track, mp4, webm};

/// How high a line is by which WebVTT counts, as a share of the picture.
const LINE: f32 = 0.0533;

/// A text, and when it shows.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Cue {
    /// From when to when.
    pub time: Range<Duration>,
    /// What it says, in one or more lines. Tags for bold and such are left out.
    pub text: String,
    /// How far down the picture it starts, from 0 to 1. `None` for at its bottom.
    pub top: Option<f32>,
}

impl Cue {
    /// `text`, at the bottom.
    pub fn new(time: Range<Duration>, text: impl Into<String>) -> Self {
        Self {
            time,
            text: text.into(),
            top: None,
        }
    }
}

/// The cues of one language, in the order they show.
///
/// ```
/// use std::time::Duration;
/// use aurea_media::subtitles::Subtitles;
///
/// let file = "WEBVTT\n\n00:01.000 --> 00:03.500\nHello <i>there</i>\n";
/// let subtitles = Subtitles::read(file)?;
/// let mut now = subtitles.at(Duration::from_secs(2));
/// assert_eq!(now.next().map(|cue| cue.text.as_str()), Some("Hello there"));
/// # Ok::<(), aurea_media::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subtitles {
    cues: Vec<Cue>,
}

impl Subtitles {
    /// Those with `cues`, in any order.
    pub fn new(cues: impl Into<Vec<Cue>>) -> Self {
        let mut cues = cues.into();
        cues.sort_by_key(|cue| cue.time.start);
        Self { cues }
    }

    /// Reads the text of a WebVTT, SubRip or TTML file.
    ///
    /// # Errors
    ///
    /// [`Error::Damaged`] when it is none of them.
    pub fn read(text: &str) -> Result<Self, Error> {
        let text = text.trim_start_matches('\u{feff}');
        if text.trim_start().starts_with('<') {
            return ttml::read(text).map(Self::new);
        }
        let mut cues = Vec::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let Some((time, top)) = read_timing(line) else {
                continue;
            };
            let mut words = String::new();
            for line in lines.by_ref().take_while(|line| !line.trim().is_empty()) {
                if !words.is_empty() {
                    words.push('\n');
                }
                words.push_str(line);
            }
            cues.extend(cue(time, &words, top));
        }
        if cues.is_empty() && !text.starts_with("WEBVTT") && !text.trim().is_empty() {
            return Err(Error::Damaged);
        }
        Ok(Self::new(cues))
    }

    /// Reads all of a subtitle track of an MP4 or WebM file. `index` counts those that
    /// [`Tracks::read`](crate::Tracks::read) lists.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when there is no such track.
    pub fn from_file(mut source: impl Source, index: usize) -> Result<Self, Error> {
        if webm::is_in(&mut source)? {
            let mut reader = webm::Reader::nth(source, Track::Subtitles, index)?;
            return reader.read_subtitles();
        }
        Self::from_mp4(source, index, None)
    }

    /// `end` is that of the last one, when it is not that of the file.
    fn from_mp4(source: impl Source, index: usize, end: Option<Duration>) -> Result<Self, Error> {
        let mut reader = mp4::Reader::nth(source, Track::Subtitles, index)?;
        let last = end.or(reader.duration()).unwrap_or(Duration::MAX);
        let format = Format::of(reader.codec())?;
        let mut cues = Vec::new();
        let mut packet = Vec::new();
        let mut next = reader.next_packet(&mut packet)?;
        while let Some(start) = next {
            // one that is damaged shows nothing
            let timed = (format == Format::Ttml)
                .then(|| ttml::read(&String::from_utf8_lossy(&packet)).unwrap_or_default());
            let texts = format.texts(&packet);
            next = reader.next_packet(&mut packet)?;
            // each shows until the next, which can be an empty one
            let end = next.unwrap_or(last);
            cues.extend(texts.iter().filter_map(|text| text.cue(start..end)));
            for cue in timed.unwrap_or_default() {
                let time = cue.time.start.max(start)..cue.time.end.min(end);
                push_joined(&mut cues, Cue { time, ..cue });
            }
        }
        Ok(Self::new(cues))
    }

    /// Reads the fragments of an MP4 file, up to `end`.
    #[cfg(feature = "std")]
    pub(crate) fn from_fragments(bytes: &[u8], end: Duration) -> Result<Self, Error> {
        Self::from_mp4(bytes, 0, Some(end))
    }

    /// Adds `cue`, unless it is there. One over the end of a part is in the next as well.
    #[cfg(feature = "std")]
    pub(crate) fn add(&mut self, cue: Cue) {
        let start = cue.time.start;
        let from = self.cues.partition_point(|other| other.time.start < start);
        let mut same = self.cues[from..].iter();
        let mut same = same.by_ref().take_while(|other| other.time.start == start);
        if !same.any(|other| *other == cue) {
            let at = self.cues.partition_point(|other| other.time.start <= start);
            self.cues.insert(at, cue);
        }
    }

    /// Drops what is over at `time`.
    #[cfg(feature = "std")]
    pub(crate) fn drop_before(&mut self, time: Duration) {
        self.cues.retain(|cue| cue.time.end > time);
    }

    /// All cues.
    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    /// When what shows changes next after `time`. `None` when nothing follows.
    pub fn change_after(&self, time: Duration) -> Option<Duration> {
        let begun = self.cues.partition_point(|cue| cue.time.start <= time);
        let next = self.cues.get(begun).map(|cue| cue.time.start);
        let ends = self.at(time).map(|cue| cue.time.end);
        ends.chain(next).min()
    }

    /// Those that show at `time`.
    pub fn at(&self, time: Duration) -> impl Iterator<Item = &Cue> {
        let begun = self.cues.partition_point(|cue| cue.time.start <= time);
        let begun = self.cues[..begun].iter();
        begun.filter(move |cue| cue.time.end > time)
    }
}

/// How the packets of a subtitle track hold their text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// The text alone.
    Plain,
    /// The name of a WebVTT cue, its settings and its text, each from a line of its own on.
    WebVtt,
    /// WebVTT in the boxes of MP4.
    Mp4WebVtt,
    /// The timed text of 3GPP, which most MP4 files have.
    Mp4Text,
    /// TTML, a whole document in each packet, with the times of its texts.
    Ttml,
}

/// A text in a packet.
pub(crate) struct Text {
    words: String,
    top: Option<f32>,
}

impl Text {
    pub(crate) fn cue(&self, time: Range<Duration>) -> Option<Cue> {
        cue(time, &self.words, self.top)
    }
}

impl Format {
    pub(crate) fn of(codec: &Codec) -> Result<Self, Error> {
        match codec {
            Codec::Subtitles(format) => Ok(*format),
            _ => Err(Error::Unsupported),
        }
    }

    /// The texts in a packet, which shows none when it is there to end the last.
    pub(crate) fn texts(self, packet: &[u8]) -> Vec<Text> {
        let plain = |bytes: &[u8], settings: &str| Text {
            words: String::from_utf8_lossy(bytes).into_owned(),
            top: read_top(settings),
        };
        match self {
            // these have times of their own
            Self::Ttml => Vec::new(),
            Self::Plain => Vec::from([plain(packet, "")]),
            Self::WebVtt => {
                let mut parts = packet.splitn(3, |byte| *byte == b'\n').skip(1);
                let settings = String::from_utf8_lossy(parts.next().unwrap_or_default());
                Vec::from([plain(parts.next().unwrap_or_default(), &settings)])
            }
            Self::Mp4WebVtt => {
                let cues = Boxes(packet).filter(|(name, _)| name == b"vttc");
                let texts = cues.filter_map(|(_, cue)| {
                    let settings = find(cue, b"sttg").unwrap_or_default();
                    Some(plain(
                        find(cue, b"payl")?,
                        &String::from_utf8_lossy(settings),
                    ))
                });
                texts.collect()
            }
            Self::Mp4Text => {
                let text = packet.split_first_chunk().and_then(|(len, rest)| {
                    let len = u16::from_be_bytes(*len);
                    rest.get(..len.into())
                });
                let text = text.unwrap_or_default();
                Vec::from([match text {
                    [0xFE, 0xFF, wide @ ..] => {
                        let units = wide.as_chunks().0.iter().copied().map(u16::from_be_bytes);
                        let words = char::decode_utf16(units);
                        Text {
                            words: words
                                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                                .collect(),
                            top: None,
                        }
                    }
                    text => plain(text, ""),
                }])
            }
        }
    }
}

/// Adds `cue`, which can go on with one that was cut where a packet ended.
fn push_joined(cues: &mut Vec<Cue>, cue: Cue) {
    let is_before = |old: &&mut Cue| {
        old.time.end == cue.time.start && old.text == cue.text && old.top == cue.top
    };
    if cue.time.is_empty() {
        return;
    }
    match cues.iter_mut().rev().take(8).find(is_before) {
        Some(old) => old.time.end = cue.time.end,
        None => cues.push(cue),
    }
}

/// `None` for one that shows nothing.
fn cue(time: Range<Duration>, words: &str, top: Option<f32>) -> Option<Cue> {
    let text = plain(words);
    let text = text.trim();
    // SubRip has the places of another format
    let is_high = ["{\\an7}", "{\\an8}", "{\\an9}"]
        .iter()
        .any(|tag| words.contains(tag));
    (!text.is_empty() && !time.is_empty()).then(|| Cue {
        time,
        text: text.into(),
        top: if is_high { Some(0.0) } else { top },
    })
}

/// `words` without tags, and with what stands for other letters replaced.
fn plain(words: &str) -> String {
    const NAMES: [(&str, &str); 8] = [
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", "\u{a0}"),
        ("&lrm;", "\u{200e}"),
        ("&rlm;", "\u{200f}"),
    ];
    let mut out = String::with_capacity(words.len());
    let mut rest = words;
    while let Some(at) = rest.find(['<', '{', '&']) {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let name = NAMES.iter().find(|(name, _)| after.starts_with(name));
        rest = if let Some((name, letter)) = name {
            out.push_str(letter);
            &after[name.len()..]
        } else if let Some(end) = tag(after) {
            &after[end..]
        } else {
            out.push_str(&after[..1]);
            &after[1..]
        };
    }
    out.push_str(rest);
    out
}

/// The length of the tag that `text` starts with.
fn tag(text: &str) -> Option<usize> {
    let mut letters = text.chars();
    let (first, second) = (letters.next()?, letters.next()?);
    let end = match (first, second) {
        ('<', second) if second == '/' || second.is_ascii_alphanumeric() => text.find('>')?,
        ('{', '\\') => text.find('}')?,
        _ => return None,
    };
    Some(end + 1)
}

/// When a cue shows, and its place, from the line before its text.
fn read_timing(line: &str) -> Option<(Range<Duration>, Option<f32>)> {
    let (start, rest) = line.split_once("-->")?;
    let rest = rest.trim_start();
    let (end, settings) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    Some((read_time(start)?..read_time(end)?, read_top(settings)))
}

/// A time such as `01:02:03.450`, where the hours can be left out. SubRip has a comma in it.
fn read_time(text: &str) -> Option<Duration> {
    let (clock, fraction) = text
        .trim()
        .split_once(['.', ','])
        .unwrap_or((text.trim(), ""));
    let seconds = clock.split(':').try_fold(0_u64, |sum, field| {
        sum.checked_mul(60)?.checked_add(field.trim().parse().ok()?)
    })?;
    let digits = fraction.bytes().chain([b'0'; 3]).take(3);
    let millis = digits.into_iter().try_fold(0, |sum, digit| {
        digit
            .is_ascii_digit()
            .then(|| sum * 10 + u64::from(digit - b'0'))
    })?;
    Some(Duration::from_secs(seconds).saturating_add(Duration::from_millis(millis)))
}

/// The nanoseconds that a WebVTT part of an HLS stream tells to add to its times, to have those of
/// the MPEG-TS parts that play with it.
#[cfg(feature = "std")]
pub(crate) fn read_map(text: &str) -> Option<i64> {
    let mut head = text.lines().take_while(|line| !line.trim().is_empty());
    let map = head.find_map(|line| line.trim().strip_prefix("X-TIMESTAMP-MAP="))?;
    let get = |name| {
        let mut fields = map.split(',').filter_map(|field| field.split_once(':'));
        fields.find(|(other, _)| other.trim() == name)
    };
    let (_, ticks) = get("MPEGTS")?;
    let ticks: i64 = ticks.trim().parse().ok()?;
    let (_, local) = get("LOCAL")?;
    let local = i64::try_from(read_time(local)?.as_nanos()).ok()?;
    // 90,000 in a second
    ticks
        .checked_mul(100_000)?
        .checked_div(9)?
        .checked_sub(local)
}

/// The place that the settings of a WebVTT cue give.
fn read_top(settings: &str) -> Option<f32> {
    let mut settings = settings.split_whitespace();
    let line = settings.find_map(|setting| setting.strip_prefix("line:"))?;
    let line = line.split(',').next()?;
    let top = match line.strip_suffix('%') {
        Some(share) => share.parse::<f32>().ok()? / 100.0,
        None => line.parse::<f32>().ok()? * LINE,
    };
    // lines below 0 count from the bottom
    (0.0..=1.0).contains(&top).then_some(top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tracks;

    const fn ms(time: u64) -> Duration {
        Duration::from_millis(time)
    }

    #[test]
    fn webvtt_is_read_without_its_notes_styles_and_tags() {
        let file = "\u{feff}WEBVTT - x\r\nX: y\r\n\r\nNOTE no\r\nmore\r\n\r\nSTYLE\r\n::cue { color: red }\r\n\r\n\
            name\r\n00:02.000 --> 01:00:03.250 align:start line:10%\r\n<v Ann>One &amp; <b>two</b>\r\nthree < 4\r\n\r\n\
            00:01.000 --> 00:02.500 line:-1\r\nfirst";
        let subtitles = Subtitles::read(file).expect("WebVTT");
        let [first, second] = subtitles.cues() else {
            panic!("{subtitles:?}");
        };
        assert_eq!(*first, Cue::new(ms(1000)..ms(2500), "first"));
        assert_eq!(second.text, "One & two\nthree < 4");
        assert_eq!(second.time, ms(2000)..ms(3_603_250));
        assert_eq!(second.top, Some(0.1));
        assert_eq!(subtitles.at(ms(2000)).count(), 2);
        assert_eq!(subtitles.at(ms(2500)).count(), 1);
        assert_eq!(subtitles.change_after(ms(0)), Some(ms(1000)));
        assert_eq!(subtitles.change_after(ms(2000)), Some(ms(2500)));
        assert_eq!(subtitles.change_after(ms(3_603_250)), None);
    }

    #[cfg(feature = "std")]
    #[test]
    fn a_map_tells_how_far_the_times_are_off() {
        let map = "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:01.000,MPEGTS:900000\n\n";
        assert_eq!(read_map(map), Some(9_000_000_000));
        assert_eq!(read_map("WEBVTT\n\n"), None);
    }

    #[test]
    fn subrip_is_read_and_other_text_is_not() {
        let file = "1\n00:00:01,500 --> 00:00:02,000\n{\\an8}<i>up</i>\n\n2\n00:00:03,000 --> 00:00:03,000\nnever\n";
        let subtitles = Subtitles::read(file).expect("SubRip");
        let [cue] = subtitles.cues() else {
            panic!("{subtitles:?}");
        };
        assert_eq!((cue.text.as_str(), cue.top), ("up", Some(0.0)));
        assert_eq!(cue.time, ms(1500)..ms(2000));
        assert_eq!(Subtitles::read("<html>"), Err(Error::Damaged));
    }

    fn element(id: u32, parts: &[&[u8]]) -> Vec<u8> {
        let data = parts.concat();
        let id = id.to_be_bytes();
        let used = id.iter().position(|byte| *byte != 0).expect("an identity");
        let len = u32::try_from(data.len()).expect("a small one") | 0x1000_0000;
        [&id[used..], &len.to_be_bytes(), &data].concat()
    }

    fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let data = parts.concat();
        let len = u32::try_from(data.len() + 8).expect("a small box");
        [&len.to_be_bytes()[..], name, &data].concat()
    }

    /// A German track of plain text and an unnamed one of WebVTT, with a cue each.
    fn webm() -> Vec<u8> {
        let german = element(
            0xAE,
            &[
                &element(0xD7, &[&[1]]),
                &element(0x86, &[b"S_TEXT/UTF8"]),
                &element(0x22_B59C, &[b"ger"]),
                &element(0x536E, &[b"Deutsch"]),
                &element(0x88, &[&[0]]),
            ],
        );
        let other = element(
            0xAE,
            &[
                &element(0xD7, &[&[2]]),
                &element(0x86, &[b"D_WEBVTT/SUBTITLES"]),
                &element(0x22_B59C, &[b"und"]),
            ],
        );
        // half a second after the cluster, for two
        let group = |track: u8, text: &[u8]| {
            let block = element(0xA1, &[&[0x80 | track, 1, 0xF4, 0], text]);
            element(0xA0, &[&block, &element(0x9B, &[&[7, 0xD0]])])
        };
        let cluster = element(
            0x1F43_B675,
            &[
                &element(0xE7, &[&[3, 0xE8]]),
                &group(1, b"Hallo"),
                &group(2, b"1\nline:0\n<b>Hello</b>"),
            ],
        );
        let tracks = element(0x1654_AE6B, &[&german, &other]);
        let segment = element(0x1853_8067, &[&tracks, &cluster]);
        [element(0x1A45_DFA3, &[]), segment].concat()
    }

    #[test]
    fn a_track_of_a_webm_file_is_chosen_by_its_label() {
        let file = webm();
        let tracks = Tracks::read(&file[..]).expect("tracks");
        assert!(tracks.sounds.is_empty());
        let [german, other] = &tracks.subtitles[..] else {
            panic!("{tracks:?}");
        };
        assert_eq!(
            (&*german.name, german.language.as_deref()),
            ("Deutsch", Some("ger"))
        );
        assert!(!german.is_default && other.is_default);
        assert_eq!(other.language, None);
        let read = |at| Subtitles::from_file(&file[..], at).map(|read| read.cues);
        let time = ms(1500)..ms(3500);
        assert_eq!(read(0), Ok(Vec::from([Cue::new(time.clone(), "Hallo")])));
        let mut high = Cue::new(time, "Hello");
        high.top = Some(0.0);
        assert_eq!(read(1), Ok(Vec::from([high])));
        assert_eq!(read(2), Err(Error::Unsupported));
    }

    #[test]
    fn a_text_of_an_mp4_file_shows_until_the_next() {
        let numbers = |values: &[u32]| -> Vec<u8> {
            values
                .iter()
                .flat_map(|value| value.to_be_bytes())
                .collect()
        };
        let kind = boxed(b"ftyp", &[b"isom", &[0; 4]]);
        let packets = b"\0\x05Hello\0\0\0\x03yes";
        let start = u32::try_from(kind.len() + 8).expect("a small file");
        let table = boxed(
            b"stbl",
            &[
                &boxed(b"stsd", &[&numbers(&[0, 1]), &boxed(b"tx3g", &[&[0; 38]])]),
                &boxed(b"stsz", &[&numbers(&[0, 0, 3, 7, 2, 5])]),
                &boxed(b"stsc", &[&numbers(&[0, 1, 1, 3, 1])]),
                &boxed(b"stco", &[&numbers(&[0, 1, start])]),
                &boxed(b"stts", &[&numbers(&[0, 1, 3, 1000])]),
            ],
        );
        let rate = numbers(&[0, 0, 0, 1000, 3000]);
        // the language is English, in five bits a letter
        let about = boxed(b"mdhd", &[&rate, &[0x15, 0xC7, 0, 0]]);
        let media = boxed(b"mdia", &[&about, &boxed(b"minf", &[&table])]);
        let track = boxed(b"trak", &[&boxed(b"tkhd", &[&numbers(&[1])]), &media]);
        let movie = boxed(b"moov", &[&boxed(b"mvhd", &[&rate]), &track]);
        let file = [kind, boxed(b"mdat", &[packets]), movie].concat();

        let tracks = Tracks::read(&file[..]).expect("tracks");
        let label = tracks.subtitles.first().expect("a track");
        assert_eq!(label.language.as_deref(), Some("eng"));
        assert!(label.is_default);
        let subtitles = Subtitles::from_file(&file[..], 0).expect("subtitles");
        let first = Cue::new(ms(0)..ms(1000), "Hello");
        assert_eq!(
            subtitles.cues(),
            [first, Cue::new(ms(2000)..ms(3000), "yes")]
        );
    }
}
