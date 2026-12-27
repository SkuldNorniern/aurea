//! Loads a stream as it plays.

mod tracks;

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::convert::Infallible;
use core::task::Waker;
use core::time::Duration;
use core::{mem, slice};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::Wake;
use std::thread::{self, Thread};
use std::time::{Instant, SystemTime};

use super::dash::{Clock, Manifest, read_now};
use super::line::{Line, Timed, timed};
use super::text::Text;
use crate::hls::{Key, Main, Media, Part, Place, Playlist, Variant, is_playable, is_rare};
use crate::seal::Aes;
use crate::stream::{Buffer, MediaSource, WeakSource};
use crate::{Error, Loader, Request, Response, Track, Tracks};
use tracks::Choice;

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
/// The bits a second that a connection is thought to have at first.
const GUESS: u64 = 1_500_000;
/// The bytes that tell how fast loading is.
const TELLING: usize = 32 << 10;

/// A stream that loads as it plays, from the address of an HLS playlist or a DASH manifest.
///
/// It takes the best quality that the connection is fast enough for. A live stream starts near its
/// end. It reads parts in fragmented MP4, WebM, MPEG-TS, AAC and MP3. They can be encrypted with keys
/// that the playlist or the [`loader`](Loader::load_key) gives, not with those of Widevine,
/// PlayReady or FairPlay, which only their own modules have. Subtitles are read in WebVTT, also in
/// fragmented MP4.
///
/// Loading goes on as long as there is a player or another clone of the [`source`](Self::source).
///
/// ```no_run
/// use aurea_media::{Error, Loader, Request, Response, Stream};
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

/// The qualities and tracks, and what was picked.
#[derive(Debug, Default)]
struct Menu {
    qualities: Vec<Quality>,
    /// `None` for what is best for the connection.
    picked: Option<usize>,
    current: usize,
    tracks: Tracks,
    /// The sound picked, `None` for what plays when nobody picks.
    sound: Option<usize>,
    text: Option<usize>,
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
    /// Loads the playlist or manifest at `url` and what it tells, on a thread of its own. A failure is the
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
            dash: None,
            lines: Vec::new(),
            keys: Vec::new(),
            offsets: Vec::new(),
            choice: Choice::default(),
            text: None,
            buffers: 0,
            tries: FIRST_TRIES,
            speed: None,
            current: 0,
            failed: Vec::new(),
            looked: Instant::now(),
        };
        let url = url.into();
        let thread = thread::Builder::new().name("aurea-stream".into());
        if thread.spawn(move || player.run(&url)).is_err() {
            stream.source.fail(Error::NotLoaded);
        }
        stream
    }

    /// What plays.
    pub fn source(&self) -> &MediaSource {
        &self.source
    }

    /// The qualities there are. Empty until the stream is open.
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

    /// The sound and subtitles to choose from. Empty until the stream is open, and where it does not
    /// tell of any.
    pub fn tracks(&self) -> Tracks {
        lock(&self.menu).tracks.clone()
    }

    /// Which of the [tracks](Self::tracks) of sound plays.
    pub fn sound_track(&self) -> usize {
        let menu = lock(&self.menu);
        let default = || menu.tracks.sounds.iter().position(|label| label.is_default);
        menu.sound.or_else(default).unwrap_or(0)
    }

    /// Plays this one, as in another language, once it is loaded.
    pub fn set_sound_track(&self, index: usize) {
        lock(&self.menu).sound = Some(index);
    }

    /// Which of the [tracks](Self::tracks) of subtitles shows. None at the start.
    pub fn subtitle_track(&self) -> Option<usize> {
        lock(&self.menu).text
    }

    /// Loads this one into the [`subtitles`](MediaSource::subtitles) of the source, or none.
    pub fn set_subtitle_track(&self, index: Option<usize>) {
        lock(&self.menu).text = index;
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
    dash: Option<Dash>,
    /// That of the variant is the last. The one before it is the sound, when that has its own.
    lines: Vec<Line>,
    /// How many buffers the source has.
    buffers: usize,
    choice: Choice,
    text: Option<Text>,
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
    /// How often something is asked for.
    tries: u32,
}

/// A stream whose parts are told by one manifest.
struct Dash {
    manifest: Manifest,
    url: String,
    /// When it was loaded.
    loaded: Instant,
    /// What time it was for the server, since the start of 1970, and when.
    clock: (Duration, Instant),
    /// The time that the player starts at.
    base: Duration,
}

impl Dash {
    fn now(&self) -> Duration {
        self.clock.0 + self.clock.1.elapsed()
    }
}

/// The parts of a line as they are told.
enum Told {
    /// Numbered, one after the other.
    Media(Media),
    /// With their times, and whether no more follow.
    Timed(Vec<Timed>, bool),
}

/// Parts, and the address they were told at.
type Other = (Told, String);

impl Told {
    fn is_over(&self) -> bool {
        match self {
            Self::Media(media) => media.is_over,
            Self::Timed(_, is_over) => *is_over,
        }
    }

    fn is_independent(&self) -> bool {
        matches!(self, Self::Media(media) if media.is_independent)
    }

    /// The number of the part to start with.
    fn first(&self) -> u64 {
        let Self::Media(media) = self else {
            return 0;
        };
        let first = if media.is_over {
            0
        } else {
            media.parts.len().saturating_sub(LIVE)
        };
        media.parts.get(first).map_or(0, |part| part.number)
    }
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
            self.source()?.wake_later(&waker);
            if !self.step()? {
                thread::park_timeout(LOOK);
            }
        }
    }

    /// Not to be held while something loads: then it would not end when all others let go.
    fn source(&self) -> Result<MediaSource, Stop> {
        self.source.upgrade().ok_or(Stop::Alone)
    }

    /// Loads the playlists that are needed to start.
    fn open(&mut self, url: &str) -> Result<(), Stop> {
        let media = self.open_main(url)?;
        if self.main.variants.is_empty() {
            return Err(Error::Unsupported.into());
        }
        self.choice = Choice::new(&self.main);
        // HLS puts the one to start with first
        let first = if self.dash.is_some() {
            let light = |variant: &&Variant| variant.bandwidth <= GUESS;
            let light = self.main.variants.iter().filter(light).count();
            light.saturating_sub(1)
        } else {
            0
        };
        {
            let mut menu = lock(&self.menu);
            let qualities = self.main.variants.iter().map(|variant| Quality {
                size: variant.size,
                bandwidth: variant.bandwidth,
            });
            menu.qualities = qualities.collect();
            menu.tracks = self.choice.tracks();
            self.choice.sound = menu.sound;
            let last = menu.qualities.len() - 1;
            self.current = menu.picked.unwrap_or(first).min(last);
            menu.current = self.current;
        }
        let media = match media {
            Some(media) => media,
            None => self.load_first()?,
        };
        let media = self.set_base(media);
        let first = media.first();
        let source = self.source()?;
        if let Some(url) = self.sound_url(self.current) {
            let sound = self.load_told(&url)?;
            self.lines.push(line(url, sound, first));
            source.add_buffer();
            self.buffers = 1;
        }
        let url = self.main.variants[self.current].url.clone();
        let is_over = media.is_over();
        let mut line = line(url, media, first);
        line.buffer = self.buffers;
        self.lines.push(line);
        source.add_buffer();
        self.buffers += 1;
        self.tries = TRIES;
        if is_over {
            let end = self.lines.last().and_then(|line| line.parts.last());
            source.set_duration(end.map(Timed::end));
        }
        self.looked = Instant::now();
        Ok(())
    }

    /// Loads what is at `url` and learns what there is to choose from. Gives the parts when there
    /// is just one quality, and they are what is there.
    fn open_main(&mut self, url: &str) -> Result<Option<Told>, Stop> {
        let (text, url) = self.load_text(url)?;
        if Manifest::is_in(&text) {
            let manifest = Manifest::read(&text, &url)?;
            self.main = manifest.main();
            let clock = self.load_clock(manifest.clock.as_ref())?;
            self.dash = Some(Dash {
                manifest,
                url,
                loaded: Instant::now(),
                clock: (clock, Instant::now()),
                base: Duration::ZERO,
            });
            return Ok(None);
        }
        match Playlist::read(&text, &url)? {
            Playlist::Main(main) => {
                self.main = main;
                keep_playable(&mut self.main.variants);
                Ok(None)
            }
            Playlist::Media(media) => {
                self.main.variants.push(Variant {
                    url,
                    bandwidth: 0,
                    size: None,
                    codecs: String::new(),
                    sound: None,
                    subtitles: None,
                });
                Ok(Some(Told::Media(media)))
            }
        }
    }

    /// The time since the start of 1970, as the server has it when it tells.
    fn load_clock(&mut self, clock: Option<&Clock>) -> Result<Duration, Stop> {
        let told = match clock {
            Some(Clock::Now(now)) => Some(*now),
            Some(Clock::At(url)) => {
                let file = self.loader.load(&Request::new(url)).ok();
                file.and_then(|file| read_now(&String::from_utf8_lossy(&file.data)))
            }
            None => None,
        };
        let here = || SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        Ok(told.unwrap_or_else(|| here().unwrap_or_default()))
    }

    /// Lets the player start where `told` does, or near the end of a live stream.
    fn set_base(&mut self, told: Told) -> Told {
        let Some(dash) = &mut self.dash else {
            return told;
        };
        let Told::Timed(parts, is_over) = told else {
            return told;
        };
        dash.base = if is_over {
            dash.manifest.start()
        } else {
            let first = parts.get(parts.len().saturating_sub(LIVE));
            first.map_or(Duration::ZERO, |first| first.start)
        };
        Told::Timed(from_base(parts, dash.base), is_over)
    }

    /// The parts of the current variant, or of another when it does not load.
    fn load_first(&mut self) -> Result<Told, Stop> {
        loop {
            let url = self.main.variants[self.current].url.clone();
            let error = match self.load_told(&url) {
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

    /// Does what is needed most, and gives whether there was something.
    fn step(&mut self) -> Result<bool, Stop> {
        self.look_again()?;
        self.change_tracks()?;
        let places = self.places()?;
        let [_, picture] = places;
        let mut most = None;
        for (at, (line, place)) in self.lines.iter_mut().zip(places).enumerate() {
            let ahead = line.ahead(place);
            let is_needed = line.next(place).is_some() && ahead < AHEAD;
            // with about as much ahead of both, the one that is behind comes first
            let order = |ahead: Duration, place| (ahead.as_secs(), place);
            let is_first = |(_, least, first)| order(ahead, place) < order(least, first);
            if is_needed && most.is_none_or(is_first) {
                most = Some((at, ahead, place));
            }
        }
        let least = most.map_or(Duration::MAX, |(_, ahead, _)| ahead);
        if self.load_subtitles(picture, least)? {
            return Ok(true);
        }
        let Some((at, ahead, place)) = most else {
            let source = self.source()?;
            if !source.is_finished() && self.lines.iter().all(Line::is_full) {
                source.finish();
            }
            return Ok(false);
        };
        if at + 1 == self.lines.len() {
            self.change_quality(place, ahead)?;
        }
        match self.load_part(at, place) {
            Ok(()) => {}
            Err(Stop::Failed(error)) => self.pass_over_variant(place, error)?,
            Err(stop) => return Err(stop),
        }
        let start = place.saturating_sub(BEHIND);
        if !start.is_zero() {
            let buffer = self.source()?.buffer(self.lines[at].buffer);
            buffer.remove(Duration::ZERO..start);
            self.lines[at].drop_before(start);
        }
        Ok(true)
    }

    /// Where each line plays. The sound can be behind the picture when each has its own.
    fn places(&self) -> Result<[Duration; 2], Stop> {
        let source = self.source()?;
        if self.lines.len() == 1 {
            return Ok([source.place(None); 2]);
        }
        Ok([Track::Sound, Track::Video].map(|track| source.place(Some(track))))
    }

    /// Loads the next part of a line.
    fn load_part(&mut self, at: usize, place: Duration) -> Result<(), Stop> {
        let Some(next) = self.lines[at].next(place).cloned() else {
            return Ok(());
        };
        let span = self.lines[at].reach(&next, place);
        if next.part.is_missing {
            self.lines[at].add(&span, slice::from_ref(&span), place);
            self.source()?.buffer(self.lines[at].buffer).skip(span);
            return Ok(());
        }
        let is_new = self.lines[at].start != next.part.start;
        let start = match &next.part.start {
            Some(start) if is_new || !self.has_offset(&next) => Some(self.load(start)?),
            _ => None,
        };
        let begun = Instant::now();
        let data = self.load(&next.part.place)?;
        self.time(data.len(), begun.elapsed());
        let offset = self.offset(&next, start.as_deref().unwrap_or_default(), &data)?;
        let buffer = self.source()?.buffer(self.lines[at].buffer);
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
        drop(buffer);
        self.load_keys(next.part.place.key.as_ref())?;
        let buffer = self.source()?.buffer(self.lines[at].buffer);
        let line = &mut self.lines[at];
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

    /// Loads the keys that the packets of a part need, from where the playlist tells, or from the
    /// app.
    fn load_keys(&mut self, key: Option<&Key>) -> Result<(), Stop> {
        let url = key.map(|key| key.url.clone()).filter(|url| !url.is_empty());
        let missing = self.source()?.missing_keys();
        for id in missing {
            let secret = match &url {
                Some(url) => self.load_secret(url)?,
                None => self.loader.load_key(id)?,
            };
            self.source()?.add_key(id, secret);
        }
        Ok(())
    }

    fn has_offset(&self, part: &Timed) -> bool {
        let is_known = |(era, _): &(u64, i64)| *era == part.part.era;
        part.offset.is_some() || self.offsets.iter().any(is_known)
    }

    /// What to add to the times in a part, the same for all parts of an era.
    fn offset(&mut self, next: &Timed, start: &[u8], data: &[u8]) -> Result<i64, Stop> {
        if let Some(offset) = next.offset {
            return Ok(offset);
        }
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
        let (picture, sound) = match self.load_variant(best) {
            Ok(told) => told,
            // it stays with what it has
            Err(Stop::Failed(_)) => {
                self.set_failed(best);
                return Ok(());
            }
            Err(stop) => return Err(stop),
        };
        let last = self.lines.len() - 1;
        let is_independent = picture.0.is_independent() || self.main.is_independent;
        change(&mut self.lines[last], picture);
        // every packet of sound is a key frame
        if !is_independent {
            self.lines[last].go_back(place);
        }
        if let Some(sound) = sound {
            self.take_sound(sound, false)?;
        }
        self.current = best;
        lock(&self.menu).current = best;
        Ok(())
    }

    /// The parts of a variant, and of its sound when that is another than now, with the addresses
    /// of both.
    fn load_variant(&mut self, variant: usize) -> Result<(Other, Option<Other>), Stop> {
        let url = self.main.variants[variant].url.clone();
        let picture = self.load_told(&url)?;
        let sound = self.sound_url(variant);
        let is_new = |url: &String| self.lines.len() < 2 || self.lines[0].url != *url;
        let sound = match sound.filter(is_new) {
            Some(url) => Some((self.load_told(&url)?, url)),
            None => None,
        };
        Ok(((picture, url), sound))
    }

    fn set_failed(&mut self, variant: usize) {
        if !self.failed.contains(&variant) {
            self.failed.push(variant);
        }
    }

    /// Loading failed with `error`. Goes on with another variant when there is one.
    fn pass_over_variant(&mut self, place: Duration, error: Error) -> Result<(), Stop> {
        self.set_failed(self.current);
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
        self.renew_manifest()?;
        for at in 0..self.lines.len() {
            let told = self.load_told(&self.lines[at].url.clone())?;
            if !renew(&mut self.lines[at], told) {
                self.offsets.clear();
            }
        }
        self.renew_text()?;
        self.looked = Instant::now();
        Ok(())
    }

    /// Loads the manifest again when that is due.
    fn renew_manifest(&mut self) -> Result<(), Stop> {
        let due = self.dash.as_ref().and_then(|dash| {
            let wait = dash.manifest.update?;
            let url = dash.manifest.location.as_ref().unwrap_or(&dash.url);
            (dash.loaded.elapsed() >= wait).then(|| url.clone())
        });
        let Some(url) = due else {
            return Ok(());
        };
        let (text, url) = self.load_text(&url)?;
        let manifest = Manifest::read(&text, &url)?;
        if let Some(dash) = &mut self.dash {
            let old = mem::replace(&mut dash.manifest, manifest);
            dash.manifest.follow(old);
            dash.url = url;
            dash.loaded = Instant::now();
        }
        Ok(())
    }

    /// The parts that the playlist at `url` tells, or the manifest of the representation called
    /// that.
    fn load_told(&mut self, url: &str) -> Result<Told, Stop> {
        let needed = self.dash.as_ref().map(|dash| dash.manifest.needs(url));
        for place in needed.unwrap_or_default() {
            let bytes = self.load(&place)?;
            if let Some(dash) = &mut self.dash {
                dash.manifest.add(place, bytes);
            }
        }
        if let Some(dash) = &self.dash {
            let now = dash.now();
            let parts = dash.manifest.parts(url, now)?;
            let is_over = dash.manifest.is_over(now);
            return Ok(Told::Timed(from_base(parts, dash.base), is_over));
        }
        let (text, url) = self.load_text(url)?;
        match Playlist::read(&text, &url)? {
            Playlist::Media(media) => Ok(Told::Media(media)),
            Playlist::Main(_) => Err(Error::Damaged.into()),
        }
    }

    /// The text at `url`, and where it was in the end.
    fn load_text(&mut self, url: &str) -> Result<(String, String), Stop> {
        let response = self.ask(&Request::new(url))?;
        let url = response.url.unwrap_or_else(|| url.to_owned());
        Ok((String::from_utf8_lossy(&response.data).into_owned(), url))
    }

    /// The bytes at `place`, decrypted.
    fn load(&mut self, place: &Place) -> Result<Vec<u8>, Stop> {
        let mut data = self
            .ask(&Request {
                url: place.url.clone(),
                range: place.range.clone(),
            })?
            .data;
        if let Some(key) = place.key.as_ref().filter(|key| !key.is_for_packets) {
            let secret = self.load_secret(&key.url)?;
            Aes::new(secret).decrypt(key.start, &mut data)?;
        }
        Ok(data)
    }

    /// The key at `url`.
    fn load_secret(&mut self, url: &str) -> Result<[u8; 16], Stop> {
        if let Some((_, secret)) = self.keys.iter().find(|(other, _)| other == url) {
            return Ok(*secret);
        }
        let loaded = self.ask(&Request::new(url))?.data;
        let secret = loaded.try_into().map_err(|_| Error::Damaged)?;
        self.keys.push((url.to_owned(), secret));
        Ok(secret)
    }

    /// Asks the app, again after a while when it fails.
    fn ask(&mut self, request: &Request) -> Result<Response, Stop> {
        let mut tries = 0;
        loop {
            let error = match self.loader.load(request) {
                Ok(response) => return Ok(response),
                Err(error) => error,
            };
            tries += 1;
            if tries >= self.tries {
                return Err(error.into());
            }
            let end = Instant::now() + REST * (1 << (tries - 1));
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                // a change may have used up the wake for when the source goes
                thread::park_timeout(left.min(LOOK));
                self.source()?;
            }
        }
    }
}

/// `parts` on the clock of a player that starts at `base`.
fn from_base(parts: Vec<Timed>, base: Duration) -> Vec<Timed> {
    let parts = parts.into_iter().filter(|part| part.end() > base);
    let parts = parts.map(|mut part| {
        let end = part.end() - base;
        part.start = part.start.saturating_sub(base);
        part.part.duration = end - part.start;
        let base = i64::try_from(base.as_nanos()).unwrap_or(i64::MAX);
        part.offset = part.offset.map(|offset| offset.saturating_sub(base));
        part
    });
    parts.collect()
}

/// A line of the parts from the number `first` on. When there is no such part, it is the last ones.
fn line(url: String, told: Told, first: u64) -> Line {
    let media = match told {
        Told::Media(media) => media,
        Told::Timed(parts, is_over) => return Line::new(url, parts, is_over),
    };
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
    Line::new(url, timed(&media, first, Duration::ZERO), media.is_over)
}

/// Takes the parts of a line from another playlist from now on.
fn change(line: &mut Line, (told, url): Other) {
    line.change(url);
    renew(line, told);
}

/// Takes the parts that are `told` now, which can be of another quality. Gives `false`
/// when some that are not loaded are gone, and the first one there is now follows what is loaded.
fn renew(line: &mut Line, told: Told) -> bool {
    let media = match told {
        Told::Media(media) => media,
        Told::Timed(parts, is_over) => {
            (line.parts, line.is_over) = (parts, is_over);
            return true;
        }
    };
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
    line.parts = timed(&media, first, start);
    anchor.is_some()
}

/// Drops the variants with codecs that are not read, and those without a picture when others have
/// one. AV1 stays only when it is all there is.
fn keep_playable(variants: &mut Vec<Variant>) {
    const VIDEO: [&str; 4] = ["avc", "vp09", "vp9", "av01"];
    variants.retain(|variant| is_playable(&variant.codecs));
    let has_picture = |variant: &Variant| {
        let mut codecs = variant.codecs.split(',').map(str::trim);
        let is_picture = |codec: &str| VIDEO.iter().any(|name| codec.starts_with(name));
        variant.size.is_some() || codecs.any(is_picture)
    };
    if variants.iter().any(has_picture) {
        variants.retain(has_picture);
    }
    if variants.iter().any(|variant| !is_rare(&variant.codecs)) {
        variants.retain(|variant| !is_rare(&variant.codecs));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};

    /// Has the playlist, but no part of it.
    struct Broken(Sender<()>);

    impl Loader for Broken {
        fn load(&mut self, request: &Request) -> Result<Response, Error> {
            if request.url.ends_with("m3u8") {
                return Ok(Response::new(
                    "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n",
                ));
            }
            self.0.send(()).ok();
            Err(Error::NotLoaded)
        }
    }

    /// Has two qualities, the second without its sound. Tells which picture parts it is asked for,
    /// and waits before each.
    struct Silent(Sender<String>, Receiver<()>);

    impl Loader for Silent {
        fn load(&mut self, request: &Request) -> Result<Response, Error> {
            const MAIN: &str = "#EXTM3U\n\
                #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"a\",URI=\"s0.m3u8\"\n\
                #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"b\",NAME=\"b\",URI=\"s1.m3u8\"\n\
                #EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\nv0.m3u8\n\
                #EXT-X-STREAM-INF:BANDWIDTH=2,AUDIO=\"b\"\nv1.m3u8\n";
            let name = request.url.rsplit('/').next().unwrap_or_default();
            if name == "main.m3u8" {
                return Ok(Response::new(MAIN));
            }
            if name == "s1.m3u8" {
                return Ok(Response::new("no playlist"));
            }
            if let Some(name) = name.strip_suffix(".m3u8") {
                let parts = (0..5).map(|n| format!("#EXTINF:4,\n{name}-{n}.aac\n"));
                let parts: String = parts.collect();
                let text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:4\n{parts}#EXT-X-ENDLIST\n");
                return Ok(Response::new(text));
            }
            if name.starts_with('v') {
                self.0.send(name.into()).ok();
                self.1.recv().ok();
            }
            // 4 s of AAC
            Ok(Response::new(
                [0xFF, 0xF1, 0x4C, 0x80, 0x01, 0x1F, 0xFC, 0x00].repeat(188),
            ))
        }
    }

    #[test]
    fn a_quality_without_its_sound_changes_nothing() {
        let ((asked, asks), (go, wait)) = (channel(), channel());
        let stream = Stream::open("https://host/main.m3u8", Silent(asked, wait));
        assert_eq!(asks.recv().as_deref(), Ok("v0-0.aac"));
        stream.set_quality(Some(1));
        for next in ["v0-1.aac", "v0-2.aac"] {
            go.send(()).expect("it waits");
            assert_eq!(asks.recv().as_deref(), Ok(next));
            assert_eq!(stream.quality(), 0);
        }
    }

    #[test]
    fn it_ends_with_its_source_while_a_part_does_not_load() {
        let (asked, asks) = channel();
        let stream = Stream::open("https://host/a.m3u8", Broken(asked));
        asks.recv().expect("asked for the part");
        drop(stream);
        // the loader goes with the thread, long before the last try
        let mut next = Ok(());
        while next.is_ok() {
            next = asks.recv_timeout(Duration::from_secs(3));
        }
        assert_eq!(next, Err(RecvTimeoutError::Disconnected));
    }
}
