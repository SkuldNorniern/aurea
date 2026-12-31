//! HLS: the playlists that tell where the parts of a stream are, as RFC 8216 has them.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::iter::from_fn;
use core::ops::Range;
use core::time::Duration;

use crate::{Error, Track, url};

/// A playlist: the qualities there are, or the parts of one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Playlist {
    /// The qualities to choose from.
    Main(Main),
    /// The parts of a stream.
    Media(Media),
}

/// The qualities of a stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Main {
    /// The same stream in several qualities.
    pub variants: Vec<Variant>,
    /// Tracks that go with them.
    pub renditions: Vec<Rendition>,
    /// Whether it tells that every part starts with a key frame.
    pub is_independent: bool,
}

/// A stream in one quality.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Variant {
    /// Where its [`Media`] is told.
    pub url: String,
    /// The most bits a second it takes.
    pub bandwidth: u64,
    /// Width and height in pixels, when told.
    pub size: Option<(u32, u32)>,
    /// What decodes it, as in the `codecs` of a MIME type. Empty when not told.
    pub codecs: String,
    /// The group of [`Rendition`]s its sound is in.
    pub sound: Option<String>,
    /// The group its subtitles are in.
    pub subtitles: Option<String>,
}

/// A track that goes with a [`Variant`], such as its sound in one language.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rendition {
    /// The picture, the sound or the subtitles.
    pub track: Track,
    /// Variants name the group they go with.
    pub group: String,
    /// What people choose it by.
    pub name: String,
    /// As in `en-GB`.
    pub language: Option<String>,
    /// Whether it plays when nothing else is chosen.
    pub is_default: bool,
    /// Whether it is no choice, but what is told in another language than that of the sound.
    pub is_forced: bool,
    /// Where its [`Media`] is told. `None` when it is in the parts of the variant.
    pub url: Option<String>,
}

/// A stream in parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Media {
    /// The longest a part is. A live playlist changes about that often.
    pub target: Duration,
    /// The parts there are now.
    pub parts: Vec<Part>,
    /// Whether no more follow.
    pub is_over: bool,
    /// Whether it tells that every part starts with a key frame.
    pub is_independent: bool,
    /// What the last parts are made of, in order. Those of the next part are there before all of
    /// it is.
    pub pieces: Vec<Piece>,
    /// Whether the server answers a request for a playlist with more only when there is more.
    pub can_wait: bool,
    /// How far from the end of a live stream it should play at least, when told.
    pub distance: Option<Duration>,
}

/// A piece of a part of a live stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Piece {
    /// Where it is and how long it plays. The number is that of the part it is in.
    pub part: Part,
    /// Whether it starts with a key frame.
    pub is_independent: bool,
}

/// A part of a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Part {
    /// Counts the parts of the stream, from its start or since some time.
    pub number: u64,
    /// How long it plays.
    pub duration: Duration,
    /// Where it is.
    pub place: Place,
    /// What comes before it in MP4, the same one for many parts.
    pub start: Option<Arc<Place>>,
    /// Counts the changes in what times and codecs there are, such as around advertisements.
    pub era: u64,
    /// Whether it cannot be loaded.
    pub is_missing: bool,
}

/// Bytes to load.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Place {
    /// The file.
    pub url: String,
    /// Which bytes of it, all without.
    pub range: Option<Range<u64>>,
    /// What decrypts them.
    pub key: Option<Key>,
}

/// AES-128, in CBC mode for whole files.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Key {
    /// Where the 16 bytes of the key are. Empty when the playlist tells it in a way that only some
    /// know, and the app has to have the key.
    pub url: String,
    /// Whether it is for the packets in the file, which tell the rest, and not for all of it.
    pub is_for_packets: bool,
    /// What the first block is mixed with.
    pub start: [u8; 16],
}

impl Playlist {
    /// Reads the playlist in `text`, which was loaded from `url`. The addresses in it come out
    /// whole.
    ///
    /// # Errors
    ///
    /// [`Error::Damaged`] when it is no playlist, and [`Error::Unsupported`] when its parts are
    /// encrypted in a way that needs more than a key.
    pub fn read(text: &str, url: &str) -> Result<Self, Error> {
        let text = text.trim_start_matches('\u{feff}');
        if !text.starts_with("#EXTM3U") {
            return Err(Error::Damaged);
        }
        let mut reader = Reader {
            url,
            ..Reader::default()
        };
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            reader.read(line)?;
        }
        Ok(if reader.main.variants.is_empty() {
            Self::Media(reader.media)
        } else {
            Self::Main(reader.main)
        })
    }
}

/// A key as its tag tells it.
#[derive(Clone)]
struct KeyTag {
    url: String,
    is_for_packets: bool,
    /// The number of the part when not told.
    start: Option<[u8; 16]>,
}

impl KeyTag {
    fn of(&self, number: u64) -> Key {
        Key {
            url: self.url.clone(),
            is_for_packets: self.is_for_packets,
            start: self.start.unwrap_or(u128::from(number).to_be_bytes()),
        }
    }
}

/// What the lines so far tell of the next part.
#[derive(Default)]
struct Reader<'a> {
    url: &'a str,
    main: Main,
    media: Media,
    /// The variant whose address is on the next line.
    variant: Option<Variant>,
    number: u64,
    era: u64,
    duration: Option<Duration>,
    /// The length of the range and where it starts, after the last one when not told.
    range: Option<(u64, Option<u64>)>,
    /// Where the last range ended, and in which file.
    last: Option<(String, u64)>,
    /// The same for the pieces.
    last_piece: Option<(String, u64)>,
    key: Option<KeyTag>,
    /// Whether that was told after the last part. Others can tell the same one in their way.
    is_key_new: bool,
    start: Option<Arc<Place>>,
    is_missing: bool,
}

impl Reader<'_> {
    fn read(&mut self, line: &str) -> Result<(), Error> {
        if !line.starts_with('#') {
            return self.read_address(line);
        }
        let (tag, value) = line.split_once(':').unwrap_or((line, ""));
        match tag {
            "#EXT-X-STREAM-INF" => self.variant = Some(read_variant(value)),
            "#EXT-X-MEDIA" => self.main.renditions.extend(read_rendition(value, self.url)),
            "#EXT-X-INDEPENDENT-SEGMENTS" => {
                self.main.is_independent = true;
                self.media.is_independent = true;
            }
            "#EXT-X-ENDLIST" => self.media.is_over = true,
            "#EXT-X-TARGETDURATION" => {
                self.media.target = Duration::from_secs(value.parse().unwrap_or(0));
            }
            "#EXT-X-MEDIA-SEQUENCE" => self.number = number(value)?,
            "#EXT-X-DISCONTINUITY-SEQUENCE" => self.era = number(value)?,
            "#EXT-X-DISCONTINUITY" => self.era = self.era.saturating_add(1),
            "#EXT-X-GAP" => self.is_missing = true,
            "#EXTINF" => self.duration = Some(duration(value).ok_or(Error::Damaged)?),
            "#EXT-X-BYTERANGE" => self.range = Some(range(value).ok_or(Error::Damaged)?),
            "#EXT-X-SERVER-CONTROL" => self.read_control(value),
            "#EXT-X-PART" => self.read_piece(value)?,
            "#EXT-X-KEY" => self.read_key(value)?,
            "#EXT-X-MAP" => self.start = Some(self.read_start(value)?),
            // many tags are for others
            _ => {}
        }
        Ok(())
    }

    fn read_address(&mut self, line: &str) -> Result<(), Error> {
        let address = url::join(self.url, line);
        if let Some(variant) = self.variant.take() {
            self.main.variants.push(Variant {
                url: address,
                ..variant
            });
            return Ok(());
        }
        let Some(duration) = self.duration.take() else {
            return Ok(());
        };
        let range = match self.range.take() {
            Some(range) => Some(follow(range, &address, &mut self.last)?),
            None => None,
        };
        let part = self.part(address, range, duration)?;
        self.media.parts.push(Part {
            is_missing: self.is_missing,
            ..part
        });
        self.number = self.number.checked_add(1).ok_or(Error::Damaged)?;
        self.is_missing = false;
        Ok(())
    }

    /// What is at `url`, with what the lines before tell of it.
    fn part(
        &mut self,
        url: String,
        range: Option<Range<u64>>,
        duration: Duration,
    ) -> Result<Part, Error> {
        self.is_key_new = false;
        let is_sealed = self.key.as_ref().is_some_and(|key| key.is_for_packets);
        // MPEG-TS and AAC have another way for that
        if is_sealed && self.start.is_none() {
            return Err(Error::Unsupported);
        }
        Ok(Part {
            number: self.number,
            duration,
            place: Place {
                url,
                range,
                key: self.key.as_ref().map(|key| key.of(self.number)),
            },
            start: self.start.clone(),
            era: self.era,
            is_missing: false,
        })
    }

    fn read_piece(&mut self, value: &str) -> Result<(), Error> {
        let get = |name| {
            let found = attributes(value).find(|(other, _)| *other == name);
            found.map(|(_, value)| value)
        };
        let address = url::join(self.url, get("URI").ok_or(Error::Damaged)?);
        let length = get("DURATION").and_then(duration).ok_or(Error::Damaged)?;
        let bytes = match get("BYTERANGE") {
            Some(text) => {
                let told = range(text).ok_or(Error::Damaged)?;
                Some(follow(told, &address, &mut self.last_piece)?)
            }
            None => None,
        };
        let part = self.part(address, bytes, length)?;
        self.media.pieces.push(Piece {
            part: Part {
                is_missing: get("GAP") == Some("YES"),
                ..part
            },
            is_independent: get("INDEPENDENT") == Some("YES"),
        });
        Ok(())
    }

    fn read_control(&mut self, value: &str) {
        let mut far = None;
        let mut near = None;
        for (name, value) in attributes(value) {
            match name {
                "CAN-BLOCK-RELOAD" => self.media.can_wait = value == "YES",
                "HOLD-BACK" => far = duration(value),
                "PART-HOLD-BACK" => near = duration(value),
                _ => {}
            }
        }
        self.media.distance = near.or(far);
    }

    fn read_key(&mut self, value: &str) -> Result<(), Error> {
        let get = |name| attributes(value).find(|(other, _)| *other == name);
        let is_for_packets = match get("METHOD") {
            Some((_, "NONE")) => {
                self.key = None;
                return Ok(());
            }
            Some((_, "AES-128")) => false,
            Some((_, "SAMPLE-AES" | "SAMPLE-AES-CTR")) => true,
            _ => return Err(Error::Unsupported),
        };
        let is_told = get("KEYFORMAT").is_none_or(|(_, format)| format == "identity");
        if !is_told && !is_for_packets {
            return Err(Error::Unsupported);
        }
        let is_known = self.key.as_ref().is_some_and(|key| !key.url.is_empty());
        if !is_told && self.is_key_new && is_known {
            return Ok(());
        }
        let (_, address) = get("URI").ok_or(Error::Damaged)?;
        let start = match get("IV") {
            Some((_, text)) => {
                let digits = text.trim_start_matches("0x").trim_start_matches("0X");
                let start = u128::from_str_radix(digits, 16).map_err(|_| Error::Damaged)?;
                Some(start.to_be_bytes())
            }
            None => None,
        };
        self.key = Some(KeyTag {
            url: if is_told {
                url::join(self.url, address)
            } else {
                String::new()
            },
            is_for_packets,
            start,
        });
        self.is_key_new = true;
        Ok(())
    }

    fn read_start(&self, value: &str) -> Result<Arc<Place>, Error> {
        let get = |name| attributes(value).find(|(other, _)| *other == name);
        let (_, address) = get("URI").ok_or(Error::Damaged)?;
        let range = match get("BYTERANGE") {
            Some((_, text)) => {
                let (len, at) = range(text).ok_or(Error::Damaged)?;
                let at = at.unwrap_or(0);
                Some(at..at.checked_add(len).ok_or(Error::Damaged)?)
            }
            None => None,
        };
        Ok(Arc::new(Place {
            url: url::join(self.url, address),
            range,
            key: self.key.as_ref().map(|key| key.of(self.number)),
        }))
    }
}

/// Whether `codecs` has one that few graphics cards decode, so another is better when there is one.
#[cfg(feature = "std")]
pub(crate) fn is_rare(codecs: &str) -> bool {
    ["av01", "hvc1", "hev1"]
        .iter()
        .any(|name| codecs.contains(name))
}

/// Whether all of `codecs`, as in a MIME type, have a decoder.
#[cfg(feature = "std")]
pub(crate) fn is_playable(codecs: &str) -> bool {
    /// AV1 is named with its profile, level and bits: `av01.0.04M.08`.
    fn is_av1(codec: &str) -> bool {
        let mut fields = codec.split('.');
        fields.next() == Some("av01")
            && fields.next().is_none_or(|profile| profile == "0")
            && fields
                .nth(1)
                .is_none_or(|bits| bits == "08" || bits == "10")
    }
    /// H.265 with its profile, of which those for screens and layers have no decoder:
    /// `hvc1.2.4.L120.B0`.
    fn is_h265(codec: &str) -> bool {
        let mut fields = codec.split('.');
        let is_named = matches!(fields.next(), Some("hvc1" | "hev1"));
        is_named
            && fields
                .next()
                .is_none_or(|profile| matches!(profile, "1" | "2" | "3" | "4"))
    }
    // subtitles are no reason to leave out the rest
    const KNOWN: [&str; 10] = [
        "avc1", "avc3", "vp09", "vp9", "mp4a", "opus", "Opus", "vorbis", "wvtt", "stpp",
    ];
    let mut codecs = codecs.split(',').map(str::trim);
    codecs.all(|codec| {
        codec.is_empty()
            || is_av1(codec)
            || is_h265(codec)
            || KNOWN.iter().any(|known| codec.starts_with(known))
    })
}

fn read_variant(value: &str) -> Variant {
    let mut variant = Variant {
        url: String::new(),
        bandwidth: 0,
        size: None,
        codecs: String::new(),
        sound: None,
        subtitles: None,
    };
    for (name, value) in attributes(value) {
        match name {
            "BANDWIDTH" => variant.bandwidth = value.parse().unwrap_or(0),
            "RESOLUTION" => {
                let size = value.split_once(['x', 'X']);
                variant.size = size.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
            }
            "CODECS" => variant.codecs = value.into(),
            "AUDIO" => variant.sound = Some(value.into()),
            "SUBTITLES" => variant.subtitles = Some(value.into()),
            _ => {}
        }
    }
    variant
}

/// `None` for one that is in the pictures, as closed captions are.
fn read_rendition(value: &str, base: &str) -> Option<Rendition> {
    let mut track = None;
    let mut rendition = Rendition {
        track: Track::Sound,
        group: String::new(),
        name: String::new(),
        language: None,
        is_default: false,
        is_forced: false,
        url: None,
    };
    for (name, value) in attributes(value) {
        match name {
            "TYPE" if value == "AUDIO" => track = Some(Track::Sound),
            "TYPE" if value == "VIDEO" => track = Some(Track::Video),
            "TYPE" if value == "SUBTITLES" => track = Some(Track::Subtitles),
            "GROUP-ID" => rendition.group = value.into(),
            "NAME" => rendition.name = value.into(),
            "LANGUAGE" => rendition.language = Some(value.into()),
            "DEFAULT" => rendition.is_default = value == "YES",
            "FORCED" => rendition.is_forced = value == "YES",
            "URI" => rendition.url = Some(url::join(base, value)),
            _ => {}
        }
    }
    rendition.track = track?;
    Some(rendition)
}

/// The names and values in a list of them, the values without their quotes.
fn attributes(list: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = list;
    from_fn(move || {
        let (name, after) = rest.split_once('=')?;
        let quoted = after
            .strip_prefix('"')
            .and_then(|text| text.split_once('"'));
        let value = if let Some((value, after)) = quoted {
            rest = after.split_once(',').map_or("", |(_, rest)| rest);
            value
        } else {
            let (value, after) = after.split_once(',').unwrap_or((after, ""));
            rest = after;
            value.trim()
        };
        Some((name.trim(), value))
    })
}

fn number(value: &str) -> Result<u64, Error> {
    value.trim().parse().map_err(|_| Error::Damaged)
}

/// The bytes that a length, and where it starts when told, are in the file at `url`. Else they come
/// after the `last` ones.
fn follow(
    (len, at): (u64, Option<u64>),
    url: &str,
    last: &mut Option<(String, u64)>,
) -> Result<Range<u64>, Error> {
    let before = last.take().filter(|(other, _)| other == url);
    let at = at.or(before.map(|(_, end)| end)).ok_or(Error::Damaged)?;
    let end = at.checked_add(len).ok_or(Error::Damaged)?;
    *last = Some((url.into(), end));
    Ok(at..end)
}

/// The seconds before the title of a part.
fn duration(value: &str) -> Option<Duration> {
    let (seconds, _) = value.split_once(',').unwrap_or((value, ""));
    Duration::try_from_secs_f64(seconds.trim().parse().ok()?).ok()
}

/// A length, and where it starts when told.
fn range(value: &str) -> Option<(u64, Option<u64>)> {
    let Some((len, at)) = value.split_once('@') else {
        return Some((value.trim().parse().ok()?, None));
    };
    Some((len.trim().parse().ok()?, Some(at.trim().parse().ok()?)))
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    const BASE: &str = "https://example.com/live/main.m3u8?token=a/b";

    #[cfg(feature = "std")]
    #[test]
    fn av1_is_played_with_10_bits_at_most() {
        assert!(is_playable("av01.0.04M.08, mp4a.40.2"));
        assert!(is_playable("av01.0.04M.08.0.110"));
        assert!(is_playable("av01.0.04M.10"));
        assert!(!is_playable("av01.2.04M.12"));
        assert!(!is_playable("av01.1.04M.08"));
    }

    #[cfg(feature = "std")]
    #[test]
    fn h265_is_played_but_for_screens() {
        assert!(is_playable("hvc1.2.4.L120.B0,mp4a.40.2"));
        assert!(!is_playable("hev1.9.4.L120.B0"));
    }

    #[test]
    fn a_main_playlist_tells_its_variants_and_their_sound() {
        let text = "#EXTM3U\r\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"low, stereo\",NAME=\"Deutsch\",LANGUAGE=\"de\",DEFAULT=YES,URI=\"de/a.m3u8\"\r\n\
            #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"x\",URI=\"s.m3u8\"\r\n\
            #EXT-X-STREAM-INF:BANDWIDTH=1280000,CODECS=\"avc1.4d401e,mp4a.40.2\",RESOLUTION=640x360,AUDIO=\"low, stereo\"\r\n\
            /v/360.m3u8\r\n\
            #EXT-X-STREAM-INF:BANDWIDTH=65000\r\n\
            ../sound.m3u8\r\n";
        let Ok(Playlist::Main(main)) = Playlist::read(text, BASE) else {
            panic!("no main playlist");
        };
        let [video, sound] = &main.variants[..] else {
            panic!("{:?}", main.variants);
        };
        assert_eq!(video.url, "https://example.com/v/360.m3u8");
        assert_eq!((video.bandwidth, video.size), (1_280_000, Some((640, 360))));
        assert_eq!(video.codecs, "avc1.4d401e,mp4a.40.2");
        assert_eq!(sound.url, "https://example.com/sound.m3u8");
        let [german, text] = &main.renditions[..] else {
            panic!("{:?}", main.renditions);
        };
        assert_eq!(Some(&german.group), video.sound.as_ref());
        assert_eq!(
            german.url.as_deref(),
            Some("https://example.com/live/de/a.m3u8")
        );
        assert!(german.is_default);
        assert_eq!(text.track, Track::Subtitles);
    }

    #[test]
    fn a_media_playlist_tells_its_parts() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:7\n\
            #EXT-X-MAP:URI=\"all.mp4\",BYTERANGE=\"100@0\"\n\
            #EXTINF:5.5,first\n#EXT-X-BYTERANGE:50@100\nall.mp4\n\
            #EXTINF:4,\n#EXT-X-BYTERANGE:60\nall.mp4\n\
            #EXT-X-DISCONTINUITY\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n\
            #EXTINF:4,\nlast.ts\n#EXT-X-ENDLIST\n";
        let Ok(Playlist::Media(media)) = Playlist::read(text, BASE) else {
            panic!("no media playlist");
        };
        assert!(media.is_over);
        let ranges: Vec<_> = media
            .parts
            .iter()
            .map(|part| part.place.range.clone())
            .collect();
        assert_eq!(ranges, vec![Some(100..150), Some(150..210), None]);
        let numbers: Vec<_> = media
            .parts
            .iter()
            .map(|part| (part.number, part.era))
            .collect();
        assert_eq!(numbers, [(7, 0), (8, 0), (9, 1)]);
        let start = media.parts[0]
            .start
            .as_ref()
            .map(|start| start.range.clone());
        assert_eq!(start, Some(Some(0..100)));
        assert_eq!(media.parts[1].place.key, None);
        let key = media.parts[2].place.key.as_ref();
        assert_eq!(key.map(|key| u128::from_be_bytes(key.start)), Some(9));
    }

    #[test]
    fn a_live_playlist_tells_the_pieces_of_its_last_parts() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:7\n\
            #EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,HOLD-BACK=12,PART-HOLD-BACK=1.5\n\
            #EXTINF:4,\n7.mp4\n\
            #EXT-X-PART:DURATION=2,URI=\"8.mp4\",BYTERANGE=\"50@0\",INDEPENDENT=YES\n\
            #EXT-X-PART:DURATION=2,URI=\"8.mp4\",BYTERANGE=\"60\"\n\
            #EXTINF:4,\n8.mp4\n\
            #EXT-X-PART:DURATION=2,URI=\"9.0.mp4\",GAP=YES\n\
            #EXT-X-PRELOAD-HINT:TYPE=PART,URI=\"9.1.mp4\"\n";
        let Ok(Playlist::Media(media)) = Playlist::read(text, BASE) else {
            panic!("no media playlist");
        };
        assert!(media.can_wait);
        assert_eq!(media.distance, Some(Duration::from_millis(1500)));
        assert_eq!(media.parts.len(), 2);
        let pieces = media.pieces.iter().map(|piece| {
            let Part { number, place, .. } = &piece.part;
            (*number, place.range.clone(), piece.is_independent)
        });
        let wanted = [
            (8, Some(0..50), true),
            (8, Some(50..110), false),
            (9, None, false),
        ];
        assert_eq!(pieces.collect::<Vec<_>>(), wanted);
        assert!(media.pieces[2].part.is_missing);
    }
}
