//! Loads a stream as it plays.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::convert::Infallible;
use core::slice;
use core::task::Waker;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::Wake;
use std::thread::{self, Thread};
use std::time::Instant;

use super::aes::Aes;
use super::line::{Line, Timed, timed};
use super::{Main, Media, Part, Place, Playlist, Variant};
use crate::stream::{Buffer, MediaSource, WeakSource};
use crate::{Error, Loader, Request, Response, Track};

/// How much is loaded ahead of where it plays, and kept behind.
const AHEAD: Duration = Duration::from_secs(30);
const BEHIND: Duration = Duration::from_secs(20);
/// What has to be ahead for a better quality.
const SAFE: Duration = Duration::from_secs(10);
/// How often it looks at where it plays.
const LOOK: Duration = Duration::from_millis(250);
/// The parts from the end that a live stream starts at.
const LIVE: usize = 3;
/// How often something is asked for before it plays and after that, and how long it waits after
/// the first time.
const FIRST_TRIES: u32 = 3;
const TRIES: u32 = 6;
const REST: Duration = Duration::from_millis(500);
/// The bytes that tell how fast loading is.
const TELLING: usize = 32 << 10;

/// A stream that loads as it plays, from the address of an HLS playlist.
///
/// It takes the best quality that the connection is fast enough for. A live stream starts near its
/// end. It reads parts in MPEG-TS, fragmented MP4, AAC and MP3, also when encrypted with AES-128.
///
/// Loading goes on as long as there is a player or another clone of the [`source`](Self::source).
///
/// ```no_run
/// use aurea_media::hls::Stream;
/// use aurea_media::{Error, Loader, Request, Response};
///
/// # struct Http;
/// # impl Http { fn get(&self, _: &str, _: Option<(u64, u64)>) -> Option<Vec<u8>> { None } }
/// struct Web(Http);
///
/// impl Loader for Web {
///     fn load(&mut self, request: &Request) -> Result<Response, Error> {
///         let range = request.range.as_ref().map(|range| (range.start, range.end - 1));
///         let data = self.0.get(&request.url, range).ok_or(Error::NotLoaded)?;
///         Ok(Response::new(data))
///     }
/// }
///
/// let stream = Stream::open("https://example.com/main.m3u8", Web(Http));
/// // to a player:
/// let source = stream.source();
/// ```
#[derive(Clone, Debug)]
pub struct Stream {
    source: MediaSource,
    menu: Arc<Mutex<Menu>>,
}

/// The qualities, and what was picked.
#[derive(Debug, Default)]
struct Menu {
    qualities: Vec<Quality>,
    /// `None` for what is best for the connection.
    picked: Option<usize>,
    current: usize,
}

/// A quality of a [`Stream`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Quality {
    /// Width and height in pixels, when told.
    pub size: Option<(u32, u32)>,
    /// The most bits a second it takes, 0 when not told.
    pub bandwidth: u64,
}

impl Stream {
    /// Loads the playlist at `url` and what it tells, on a thread of its own. A failure is the
    /// [`error`](MediaSource::error) of the source.
    pub fn open(url: impl Into<String>, loader: impl Loader) -> Self {
        let stream = Self {
            source: MediaSource::new(),
            menu: Arc::default(),
        };
        let player = Player {
            loader: Box::new(loader),
            source: stream.source.downgrade(),
            menu: Arc::clone(&stream.menu),
            main: Main::default(),
            lines: Vec::new(),
            keys: Vec::new(),
            offsets: Vec::new(),
            speed: None,
            current: 0,
            failed: Vec::new(),
            looked: Instant::now(),
        };
        let url = url.into();
        let thread = thread::Builder::new().name("aurea-hls".into());
        if thread.spawn(move || player.run(&url)).is_err() {
            stream.source.fail(Error::NotLoaded);
        }
        stream
    }

    /// What plays.
    pub fn source(&self) -> &MediaSource {
        &self.source
    }

    /// The qualities there are. Empty until the playlist is loaded.
    pub fn qualities(&self) -> Vec<Quality> {
        lock(&self.menu).qualities.clone()
    }

    /// Which of them is loaded now.
    pub fn quality(&self) -> usize {
        lock(&self.menu).current
    }

    /// Loads this one from now on, or with `None` the best for the connection. What is loaded
    /// already plays first.
    pub fn set_quality(&self, quality: Option<usize>) {
        lock(&self.menu).picked = quality;
    }
}

fn lock(menu: &Mutex<Menu>) -> MutexGuard<'_, Menu> {
    menu.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets the thread go on.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

struct Player {
    loader: Box<dyn Loader>,
    source: WeakSource,
    menu: Arc<Mutex<Menu>>,
    main: Main,
    /// The one for each buffer. The last is that of the variant.
    lines: Vec<Line>,
    /// Keys loaded so far, and where from.
    keys: Vec<(String, [u8; 16])>,
    /// What is added to the times in the parts of an era.
    offsets: Vec<(u64, i64)>,
    /// Bits a second.
    speed: Option<f64>,
    current: usize,
    /// Variants that did not load.
    failed: Vec<usize>,
    /// When the playlists were loaded.
    looked: Instant,
}

/// Nobody has the source any more, or it does not load.
enum Stop {
    Alone,
    Failed(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl Player {
    fn run(mut self, url: &str) {
        if let Err(Stop::Failed(error)) = self.play(url)
            && let Some(source) = self.source.upgrade()
        {
            source.fail(error);
        }
    }

    fn play(&mut self, url: &str) -> Result<Infallible, Stop> {
        let waker = Waker::from(Arc::new(Unpark(thread::current())));
        self.open(url)?;
        loop {
            let source = self.source()?;
            source.wake_later(&waker);
            if !self.step(&source)? {
                drop(source);
                thread::park_timeout(LOOK);
            }
        }
    }

    fn source(&self) -> Result<MediaSource, Stop> {
        self.source.upgrade().ok_or(Stop::Alone)
    }

    /// Loads the playlists that are needed to start.
    fn open(&mut self, url: &str) -> Result<(), Stop> {
        let (playlist, url) = self.load_playlist(url)?;
        let media = match playlist {
            Playlist::Main(main) => {
                self.main = main;
                keep_playable(&mut self.main.variants);
                None
            }
            Playlist::Media(media) => {
                self.main.variants.push(Variant {
                    url: url.clone(),
                    bandwidth: 0,
                    size: None,
                    codecs: String::new(),
                    sound: None,
                });
                Some(media)
            }
        };
        if self.main.variants.is_empty() {
            return Err(Error::Unsupported.into());
        }
        {
            let mut menu = lock(&self.menu);
            let qualities = self.main.variants.iter().map(|variant| Quality {
                size: variant.size,
                bandwidth: variant.bandwidth,
            });
            menu.qualities = qualities.collect();
            let last = menu.qualities.len() - 1;
            self.current = menu.picked.unwrap_or(0).min(last);
            menu.current = self.current;
        }
        let media = match media {
            Some(media) => media,
            None => self.load_first()?,
        };
        let first = if media.is_over {
            0
        } else {
            media.parts.len().saturating_sub(LIVE)
        };
        let first = media.parts.get(first).map_or(0, |part| part.number);
        let source = self.source()?;
        if let Some(url) = self.sound_url(self.current) {
            let sound = self.load_media(&url)?;
            self.lines.push(line(url, &sound, first));
            source.add_buffer();
        }
        let url = self.main.variants[self.current].url.clone();
        self.lines.push(line(url, &media, first));
        source.add_buffer();
        if media.is_over {
            let end = self.lines.last().and_then(|line| line.parts.last());
            source.set_duration(end.map(Timed::end));
        }
        self.looked = Instant::now();
        Ok(())
    }

    /// The playlist of the current variant, or of another when it does not load.
    fn load_first(&mut self) -> Result<Media, Stop> {
        loop {
            let url = self.main.variants[self.current].url.clone();
            let error = match self.load_media(&url) {
                Err(Stop::Failed(error)) => error,
                done => return done,
            };
            self.failed.push(self.current);
            if self.failed.len() >= self.main.variants.len() {
                return Err(error.into());
            }
            self.current = self.least();
            lock(&self.menu).current = self.current;
        }
    }

    /// The playlist with the sound of a variant, when it is not in its parts.
    fn sound_url(&self, variant: usize) -> Option<String> {
        let group = self.main.variants.get(variant)?.sound.as_ref()?;
        let sounds = self
            .main
            .renditions
            .iter()
            .filter(|rendition| rendition.track == Track::Sound && rendition.group == *group);
        let sound = sounds.max_by_key(|rendition| rendition.is_default)?;
        sound.url.clone()
    }

    /// Does what is needed most, and gives whether there was something.
    fn step(&mut self, source: &MediaSource) -> Result<bool, Stop> {
        self.look_again()?;
        let places = self.places(source);
        let mut most = None;
        for (at, (line, place)) in self.lines.iter_mut().zip(places).enumerate() {
            let ahead = line.ahead(place);
            let is_needed = line.next(place).is_some() && ahead < AHEAD;
            if is_needed && most.is_none_or(|(_, least)| ahead < least) {
                most = Some((at, ahead));
            }
        }
        let Some((at, ahead)) = most else {
            if !source.is_finished() && self.lines.iter().all(Line::is_full) {
                source.finish();
            }
            return Ok(false);
        };
        let place = places[at];
        if at + 1 == self.lines.len() {
            self.change_quality(place, ahead)?;
        }
        match self.load_part(source, at, place) {
            Ok(()) => {}
            Err(Stop::Failed(error)) => self.pass_over_variant(place, error)?,
            Err(stop) => return Err(stop),
        }
        let start = place.saturating_sub(BEHIND);
        if !start.is_zero() {
            source.buffer(at).remove(Duration::ZERO..start);
            self.lines[at].drop_before(start);
        }
        Ok(true)
    }

    /// Where each line plays. The sound can be behind the picture when each has its own.
    fn places(&self, source: &MediaSource) -> [Duration; 2] {
        if self.lines.len() == 1 {
            return [source.place(None); 2];
        }
        [Track::Sound, Track::Video].map(|track| source.place(Some(track)))
    }

    /// Loads the next part of a line.
    fn load_part(&mut self, source: &MediaSource, at: usize, place: Duration) -> Result<(), Stop> {
        let Some(next) = self.lines[at].next(place).cloned() else {
            return Ok(());
        };
        let buffer = source.buffer(at);
        let span = next.start..next.end();
        if next.part.is_missing {
            self.lines[at].add(&span, slice::from_ref(&span), place);
            buffer.skip(span);
            return Ok(());
        }
        let is_new = self.lines[at].start != next.part.start;
        let start = match &next.part.start {
            Some(start) if is_new || !self.has_offset(next.part.era) => Some(self.load(start)?),
            _ => None,
        };
        let begun = Instant::now();
        let data = self.load(&next.part.place)?;
        self.time(data.len(), begun.elapsed());
        let offset = self.offset(&next, start.as_deref().unwrap_or_default(), &data)?;
        let line = &mut self.lines[at];
        if line.jumps() || is_new || line.offset != Some(offset) {
            buffer.abort();
            buffer.set_offset(offset);
            line.offset = Some(offset);
        }
        if let Some(start) = start.filter(|_| is_new) {
            buffer.append(&start)?;
            line.start.clone_from(&next.part.start);
        }
        // a damaged part is a hole, and the next may be fine
        if buffer.append(&data).and_then(|()| buffer.end_part()) == Err(Error::Damaged) {
            buffer.abort();
        }
        let track = [Track::Video, Track::Sound].into_iter();
        let there = track
            .map(|track| buffer.buffered(track))
            .find(|there| !there.is_empty());
        line.add(&span, &there.unwrap_or_default(), place);
        if !line.jumps() {
            // pictures before the first key frame are not there after a change of quality
            buffer.skip(span);
        }
        Ok(())
    }

    fn has_offset(&self, era: u64) -> bool {
        self.offsets.iter().any(|(other, _)| *other == era)
    }

    /// What to add to the times in a part, the same for all parts of an era.
    fn offset(&mut self, next: &Timed, start: &[u8], data: &[u8]) -> Result<i64, Stop> {
        let known = self.offsets.iter().find(|(era, _)| *era == next.part.era);
        if let Some((_, offset)) = known {
            return Ok(*offset);
        }
        let mut buffer = Buffer::new();
        buffer.append(start)?;
        buffer.append(data)?;
        buffer.end_part()?;
        let first = buffer.start().ok_or(Error::Damaged)?;
        let wanted = i64::try_from(next.start.as_nanos()).unwrap_or(i64::MAX);
        let offset = wanted.saturating_sub(first);
        self.offsets.push((next.part.era, offset));
        Ok(offset)
    }

    /// Learns how fast loading is.
    fn time(&mut self, bytes: usize, took: Duration) {
        if bytes < TELLING {
            return;
        }
        let speed = bytes as f64 * 8.0 / took.as_secs_f64().max(1e-3);
        self.speed = Some(self.speed.map_or(speed, |old| old * 0.6 + speed * 0.4));
    }

    /// The variant to load now, with `ahead` loaded.
    fn best(&self, ahead: Duration) -> usize {
        let variants = &self.main.variants;
        let picked = lock(&self.menu).picked;
        if let Some(picked) = picked.filter(|at| *at < variants.len() && !self.failed.contains(at))
        {
            return picked;
        }
        let is_well = !self.failed.contains(&self.current);
        let Some(speed) = self.speed.filter(|_| variants.len() > 1) else {
            return if is_well { self.current } else { self.least() };
        };
        let now = variants[self.current].bandwidth as f64;
        let fits = |at: &usize| variants[*at].bandwidth as f64 <= speed * 0.8;
        let all = (0..variants.len()).filter(|at| !self.failed.contains(at));
        let best = all.filter(fits).max_by_key(|at| variants[*at].bandwidth);
        let best = best.unwrap_or_else(|| self.least());
        let is_better = variants[best].bandwidth as f64 > now;
        // it keeps what it has while that is good enough
        if is_well && ahead < SAFE && is_better || is_well && !is_better && now <= speed {
            return self.current;
        }
        best
    }

    /// The variant that takes the least.
    fn least(&self) -> usize {
        let all = (0..self.main.variants.len()).filter(|at| !self.failed.contains(at));
        all.min_by_key(|at| self.main.variants[*at].bandwidth)
            .unwrap_or(self.current)
    }

    /// Goes to another variant when that is better now.
    fn change_quality(&mut self, place: Duration, ahead: Duration) -> Result<(), Stop> {
        let best = self.best(ahead);
        if best == self.current {
            return Ok(());
        }
        let url = self.main.variants[best].url.clone();
        let changed = self
            .change_line(self.lines.len() - 1, url, place)
            .and_then(|()| match self.sound_url(best) {
                Some(url) if self.lines.len() > 1 && self.lines[0].url != url => {
                    self.change_line(0, url, place)
                }
                _ => Ok(()),
            });
        match changed {
            Ok(()) => {
                self.current = best;
                lock(&self.menu).current = best;
                Ok(())
            }
            // it stays with what it has
            Err(Stop::Failed(_)) => {
                self.failed.push(best);
                Ok(())
            }
            Err(stop) => Err(stop),
        }
    }

    /// Takes the parts of a line from the playlist at `url` from now on.
    fn change_line(&mut self, at: usize, url: String, place: Duration) -> Result<(), Stop> {
        let media = self.load_media(&url)?;
        self.lines[at].change(url);
        renew(&mut self.lines[at], &media);
        let is_independent = media.is_independent || self.main.is_independent;
        // every packet of sound is a key frame
        if at + 1 == self.lines.len() && !is_independent {
            self.lines[at].go_back(place);
        }
        Ok(())
    }

    /// Loading failed with `error`. Goes on with another variant when there is one.
    fn pass_over_variant(&mut self, place: Duration, error: Error) -> Result<(), Stop> {
        self.failed.push(self.current);
        if self.failed.len() >= self.main.variants.len() {
            return Err(error.into());
        }
        self.change_quality(place, Duration::ZERO)
    }

    /// Loads the playlists of a live stream again when they are old.
    fn look_again(&mut self) -> Result<(), Stop> {
        let last = self.lines.last().and_then(|line| line.parts.last());
        let wait = last.map_or(REST, |last| last.part.duration.max(REST * 2) / 2);
        if self.lines.iter().all(|line| line.is_over) || self.looked.elapsed() < wait {
            return Ok(());
        }
        for at in 0..self.lines.len() {
            let media = self.load_media(&self.lines[at].url.clone())?;
            if !renew(&mut self.lines[at], &media) {
                self.offsets.clear();
            }
        }
        self.looked = Instant::now();
        Ok(())
    }

    fn load_media(&mut self, url: &str) -> Result<Media, Stop> {
        match self.load_playlist(url)? {
            (Playlist::Media(media), _) => Ok(media),
            (Playlist::Main(_), _) => Err(Error::Damaged.into()),
        }
    }

    /// The playlist at `url`, and where it was in the end.
    fn load_playlist(&mut self, url: &str) -> Result<(Playlist, String), Stop> {
        let response = self.ask(&Request::new(url))?;
        let url = response.url.unwrap_or_else(|| url.to_owned());
        let text = String::from_utf8_lossy(&response.data);
        Ok((Playlist::read(&text, &url)?, url))
    }

    /// The bytes at `place`, decrypted.
    fn load(&mut self, place: &Place) -> Result<Vec<u8>, Stop> {
        let mut data = self
            .ask(&Request {
                url: place.url.clone(),
                range: place.range.clone(),
            })?
            .data;
        if let Some(key) = &place.key {
            let known = self.keys.iter().find(|(url, _)| *url == key.url);
            let secret = if let Some((_, secret)) = known {
                *secret
            } else {
                let loaded = self.ask(&Request::new(&key.url))?.data;
                let secret = loaded.try_into().map_err(|_| Error::Damaged)?;
                self.keys.push((key.url.clone(), secret));
                secret
            };
            Aes::new(secret).decrypt(key.start, &mut data)?;
        }
        Ok(data)
    }

    /// Asks the app, again after a while when it fails.
    fn ask(&mut self, request: &Request) -> Result<Response, Stop> {
        let most = if self.lines.is_empty() {
            FIRST_TRIES
        } else {
            TRIES
        };
        let mut tries = 0;
        loop {
            let error = match self.loader.load(request) {
                Ok(response) => return Ok(response),
                Err(error) => error,
            };
            tries += 1;
            if tries == most {
                return Err(error.into());
            }
            let end = Instant::now() + REST * (1 << (tries - 1));
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                thread::park_timeout(left);
                self.source()?;
            }
        }
    }
}

/// A line of the parts from the number `first` on. When there is no such part, it is the last ones.
fn line(url: String, media: &Media, first: u64) -> Line {
    let has_first = media.parts.iter().any(|part| part.number == first);
    let from = if media.is_over {
        0
    } else {
        media.parts.len().saturating_sub(LIVE)
    };
    let from = media.parts.get(from).map_or(0, |part| part.number);
    let first = if has_first && !media.is_over {
        first
    } else {
        from
    };
    Line::new(url, timed(media, first, Duration::ZERO), media.is_over)
}

/// Takes the parts of the playlist from `media`, which can be of another quality. Gives `false`
/// when some that are not loaded are gone, and the first one there is now follows what is loaded.
fn renew(line: &mut Line, media: &Media) -> bool {
    let first = media.parts.first().map_or(0, |part| part.number);
    let known = |part: &Part| {
        let old = line
            .parts
            .iter()
            .find(|old| old.part.number == part.number)?;
        Some((part.number, old.start))
    };
    let anchor = if media.is_over && line.is_whole {
        // it has all from the start, but the numbers can be others
        Some((first, Duration::ZERO))
    } else {
        media.parts.iter().find_map(known)
    };
    line.is_over = media.is_over;
    let end = line.end();
    let anchor = anchor.filter(|(_, start)| *start <= end.saturating_add(REST));
    let (first, start) = anchor.unwrap_or((first, end));
    line.parts = timed(media, first, start);
    anchor.is_some()
}

/// Drops the variants with codecs that are not read, and those without a picture when others have
/// one.
fn keep_playable(variants: &mut Vec<Variant>) {
    const VIDEO: [&str; 4] = ["avc1", "avc3", "vp09", "vp9"];
    const SOUND: [&str; 4] = ["mp4a", "opus", "Opus", "vorbis"];
    let is_one_of = |codec: &str, names: &[&str]| names.iter().any(|name| codec.starts_with(name));
    let codecs = |variant: &Variant| -> Vec<String> {
        let all = variant.codecs.split(',').map(str::trim);
        all.filter(|codec| !codec.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };
    variants.retain(|variant| {
        let mut codecs = codecs(variant).into_iter();
        codecs.all(|codec| is_one_of(&codec, &VIDEO) || is_one_of(&codec, &SOUND))
    });
    let has_picture = |variant: &Variant| {
        variant.size.is_some() || codecs(variant).iter().any(|codec| is_one_of(codec, &VIDEO))
    };
    if variants.iter().any(has_picture) {
        variants.retain(has_picture);
    }
}
