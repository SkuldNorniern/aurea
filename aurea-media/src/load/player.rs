//! Loads a stream as it plays.

mod parts;
mod tracks;

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::convert::Infallible;
use core::mem;
use core::ops::Range;
use core::task::Waker;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::Wake;
use std::thread::{self, Thread};
use std::time::{Instant, SystemTime};

use super::dash::{Clock, Manifest, read_now};
use super::job::{LOOK, REST, Worker};
use super::line::{Line, Timed, numbers, timed, unfinished};
use super::text::Text;
use crate::hls::{Key, Main, Media, Place, Playlist, Variant, is_playable, is_rare};
use crate::seal::Aes;
use crate::stream::{MediaSource, WeakSource};
use crate::{Error, Loader, Request, Response, Track, Tracks};
use tracks::Choice;

/// How much is loaded ahead of where it plays, and kept behind.
const AHEAD: Duration = Duration::from_secs(30);
const BEHIND: Duration = Duration::from_secs(20);
/// What has to be ahead for a better quality.
const SAFE: Duration = Duration::from_secs(10);
/// How soon it looks again for a part that should be there.
const SOON: Duration = Duration::from_millis(100);
/// The parts from the end that a live stream starts at.
const LIVE: usize = 3;
/// How often something is asked for before it plays and after that.
const FIRST_TRIES: u32 = 3;
const TRIES: u32 = 6;
/// The worker of the subtitles. Those before it are for the two buffers.
const TEXT: usize = 2;
/// The bits a second that a connection is thought to have at first.
const GUESS: u64 = 1_500_000;
/// The bytes that tell how fast loading is.
const TELLING: usize = 32 << 10;

/// A stream that loads as it plays, from the address of an HLS playlist or a DASH manifest.
///
/// It takes the best quality that the connection is fast enough for. A live stream starts near its
/// end, in low-latency HLS a second or two before it. Low-latency DASH does so too with a loader
/// that has [`load_into`](Loader::load_into) and [`another`](Loader::another).
///
/// It reads parts in fragmented MP4, WebM, MPEG-TS, AAC and MP3. They can be encrypted with keys
/// that the playlist or the [`loader`](Loader::load_key) gives, not with those of Widevine,
/// PlayReady or FairPlay, which only their own modules have. Subtitles are read in WebVTT and TTML,
/// also in fragmented MP4.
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
    /// Where a live stream is near its end, and when that was. Without a time it is there until
    /// the next part.
    live: Option<(Duration, Option<Instant>)>,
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
            base: Duration::ZERO,
            distance: None,
            measured: (0, Duration::ZERO),
            has_news: false,
            choice: Choice::default(),
            text: None,
            workers: Vec::new(),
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

    /// Where a live stream plays when it is as near to its end as it can be without waiting for
    /// parts. A player that fell behind, as after a pause, goes there. `None` when it is not live.
    pub fn live(&self) -> Option<Duration> {
        let (place, when) = lock(&self.menu).live?;
        let gone = when.map_or(Duration::ZERO, |when| when.elapsed());
        Some(place.saturating_add(gone))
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
    /// Those that load the parts for each buffer, and one for the subtitles. Empty when the app has
    /// just one loader.
    workers: Vec<Worker>,
    /// Keys loaded so far, and where from.
    keys: Vec<(String, [u8; 16])>,
    /// What is added to the times in the parts of an era, for the clock of the lines.
    offsets: Vec<(u64, i64)>,
    /// The time of the lines that the player starts at.
    base: Duration,
    /// How far from the end a live stream plays, when its parts come in pieces.
    distance: Option<Duration>,
    /// Bits a second.
    speed: Option<f64>,
    /// The bytes loaded since that was learned, and how long they took.
    measured: (usize, Duration),
    current: usize,
    /// Variants that did not load.
    failed: Vec<usize>,
    /// When the playlists were loaded.
    looked: Instant,
    /// Whether they had something new then.
    has_news: bool,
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
}

impl Dash {
    fn now(&self) -> Duration {
        self.clock.0 + self.clock.1.elapsed()
    }

    /// How long until `time` in the stream, for the server.
    fn until(&self, time: Duration) -> Duration {
        let time = self.manifest.begun.saturating_add(time);
        time.saturating_sub(self.now())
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
        match self {
            Self::Media(media) => first_of(media),
            Self::Timed(..) => 0,
        }
    }
}

fn first_of(media: &Media) -> u64 {
    let first = if media.is_over {
        0
    } else {
        media.parts.len().saturating_sub(LIVE)
    };
    media.parts.get(first).map_or(0, |part| part.number)
}

/// The number of the part to start with when it comes in pieces, where in it the player starts,
/// and how far that is from the end.
fn first_piece(media: &Media) -> Option<(u64, Duration, Duration)> {
    if media.is_over || media.pieces.is_empty() {
        return None;
    }
    let longest = media.pieces.iter().map(|piece| piece.part.duration).max()?;
    let distance = media.distance.unwrap_or(longest * 3);
    let all = timed(media, 0, Duration::ZERO);
    let place = all.last()?.end().saturating_sub(distance);
    let number = all.iter().rfind(|one| one.start <= place)?.part.number;
    let start = all.iter().find(|one| one.part.number == number)?.start;
    Some((number, place.saturating_sub(start), distance))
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
        let workers = (0..=TEXT).map_while(|_| Worker::new(self.loader.another()?));
        self.workers = workers.collect();
        if self.workers.len() <= TEXT {
            self.workers.clear();
        }
        self.open(url)?;
        loop {
            self.source()?.wake_later(&waker);
            if !self.step()? {
                let next = self.next_part().unwrap_or(LOOK);
                thread::park_timeout(next.clamp(SOON / 10, LOOK));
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
        let first = self.begin(&media);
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
            source.set_duration(end.map(|end| end.end().saturating_sub(self.base)));
        }
        self.looked = Instant::now();
        self.tell_live();
        Ok(())
    }

    /// Tells the app where a live stream is near its end.
    fn tell_live(&self) {
        let line = self.lines.last().filter(|line| !line.is_over);
        if let Some((edge, distance)) = line.and_then(|line| self.edge(&line.url)) {
            let place = edge.saturating_sub(distance).saturating_sub(self.base);
            lock(&self.menu).live = Some((place, Some(Instant::now())));
            return;
        }
        let live = line.and_then(|line| {
            let end = line.parts.last()?.end();
            let near = line.parts.get(line.parts.len().saturating_sub(LIVE))?;
            let distance = self.distance.unwrap_or(end.saturating_sub(near.start));
            Some((end.saturating_sub(distance).saturating_sub(self.base), None))
        });
        lock(&self.menu).live = live;
    }

    /// Where a stream is made whose parts load before they are whole, as the representation `id`,
    /// and how far from there it plays.
    fn edge(&self, id: &str) -> Option<(Duration, Duration)> {
        let dash = self.dash.as_ref()?;
        let early = dash.manifest.early(id)?;
        let line = self.lines.iter().find(|line| line.url == id);
        let last = line.and_then(|line| line.parts.last());
        // a few of the pieces that a part is made of
        let guess = || {
            let piece = last.map_or(REST, |last| last.part.duration.saturating_sub(early));
            (piece * 3).max(REST * 2)
        };
        let distance = self.distance.or(dash.manifest.latency);
        let edge = dash.now().saturating_sub(dash.manifest.begun);
        Some((edge, distance.unwrap_or_else(guess)))
    }

    /// How long until the server has the next part, when that is known.
    fn next_part(&self) -> Option<Duration> {
        let dash = self.dash.as_ref()?;
        let next = self.lines.iter().filter(|line| !line.is_over);
        let next = next.filter_map(|line| {
            let early = dash.manifest.early(&line.url)?;
            let last = line.parts.last()?;
            let end = last.end().saturating_add(last.part.duration);
            Some(dash.until(end.saturating_sub(early)))
        });
        next.min()
    }

    /// How long until all of `part` is made, of the representation `id`.
    fn made_after(&self, id: &str, part: &Timed) -> Duration {
        let dash = self.dash.as_ref();
        let dash = dash.filter(|dash| dash.manifest.early(id).is_some());
        dash.map_or(Duration::ZERO, |dash| dash.until(part.end()))
    }

    /// Loads what is at `url` and learns what there is to choose from. Gives the parts when there
    /// is just one quality, and they are what is there.
    fn open_main(&mut self, url: &str) -> Result<Option<Told>, Stop> {
        let (text, url) = self.load_text(url)?;
        if Manifest::is_in(&text) {
            let mut manifest = Manifest::read(&text, &url)?;
            manifest.takes_open = !self.workers.is_empty();
            self.main = manifest.main();
            let clock = self.load_clock(manifest.clock.as_ref())?;
            self.dash = Some(Dash {
                manifest,
                url,
                loaded: Instant::now(),
                clock: (clock, Instant::now()),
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

    /// Lets the player start where `told` does, or near the end of a live stream. Gives the number
    /// of the first part.
    fn begin(&mut self, told: &Told) -> u64 {
        match told {
            Told::Timed(parts, is_over) => {
                let id = &self.main.variants[self.current].url;
                let edge = self.edge(id).filter(|_| !is_over);
                if let (Some((edge, distance)), Some(first)) = (edge, parts.first()) {
                    let end = parts.last().map_or(Duration::ZERO, Timed::end);
                    self.base = edge.saturating_sub(distance).min(end).max(first.start);
                    self.distance = Some(distance);
                    return told.first();
                }
                let start = self.dash.as_ref().map(|dash| dash.manifest.start());
                let near = parts.get(parts.len().saturating_sub(LIVE));
                let near = near.map(|part| part.start).filter(|_| !is_over);
                self.base = near.or(start).unwrap_or_default();
            }
            Told::Media(media) => {
                if let Some((number, base, distance)) = first_piece(media) {
                    self.base = base;
                    self.distance = Some(distance);
                    return number;
                }
            }
        }
        told.first()
    }

    /// `range` of the lines, for the player.
    fn played(&self, range: &Range<Duration>) -> Range<Duration> {
        range.start.saturating_sub(self.base)..range.end.saturating_sub(self.base)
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
        let places = self.line_places()?;
        let mut has_news = false;
        for (at, place) in (0..self.lines.len()).zip(places) {
            let taken = self.take_part(at, place);
            has_news |= self.or_pass_over(place, taken)?;
        }
        let mut needed = Vec::new();
        for (at, (line, place)) in self.lines.iter_mut().zip(places).enumerate() {
            let ahead = line.ahead(place);
            if line.job.is_none() && ahead < AHEAD && line.next(place).is_some() {
                needed.push((at, ahead, place));
            }
        }
        let is_alone = self.workers.is_empty();
        if is_alone {
            // with about as much ahead of both, the one that is behind comes first
            needed.sort_by_key(|(_, ahead, place)| (ahead.as_secs(), *place));
            needed.truncate(1);
        }
        let least = needed.first().map_or(Duration::MAX, |(_, ahead, _)| *ahead);
        if self.load_subtitles(places[1], is_alone.then_some(least))? {
            has_news = true;
            if is_alone {
                return Ok(true);
            }
        }
        if needed.is_empty() {
            let source = self.source()?;
            if !source.is_finished() && self.lines.iter().all(Line::is_full) {
                source.finish();
            }
            return Ok(has_news);
        }
        for (at, ahead, place) in needed {
            // the next pieces of a part need those before them
            let is_key = |part: &Timed| part.is_key;
            if at + 1 == self.lines.len() && self.lines[at].next(place).is_some_and(is_key) {
                self.change_quality(place, ahead)?;
            }
            let started = self.start_part(at, place).map(|()| true);
            self.or_pass_over(place, started)?;
        }
        Ok(true)
    }

    /// Goes on with another variant when a part failed.
    fn or_pass_over(&mut self, place: Duration, done: Result<bool, Stop>) -> Result<bool, Stop> {
        match done {
            Err(Stop::Failed(error)) => self.pass_over_variant(place, error).map(|()| true),
            done => done,
        }
    }

    /// Where the player is in each line. The sound can be behind the picture when each has its own.
    fn places(&self) -> Result<[Duration; 2], Stop> {
        let source = self.source()?;
        if self.lines.len() == 1 {
            return Ok([source.place(None); 2]);
        }
        Ok([Track::Sound, Track::Video].map(|track| source.place(Some(track))))
    }

    /// The same on the clock of the lines.
    fn line_places(&self) -> Result<[Duration; 2], Stop> {
        let places = self.places()?;
        Ok(places.map(|place| place.saturating_add(self.base)))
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

    /// Learns how fast loading is.
    fn time(&mut self, bytes: usize, took: Duration) {
        self.measured.0 += bytes;
        self.measured.1 += took;
        if self.measured.0 < TELLING {
            return;
        }
        let (bytes, took) = mem::take(&mut self.measured);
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
        let safe = self
            .distance
            .map_or(SAFE, |distance| SAFE.min(distance / 2));
        if is_well && ahead < safe && is_better || is_well && !is_better && now <= speed {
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
        if self.lines.iter().all(|line| line.is_over) {
            return Ok(());
        }
        let places = self.line_places()?;
        // while it waits, it does not take what comes
        let is_idle = self.lines.iter().all(|line| line.job.is_none());
        let waits = self.lines.iter_mut().zip(places);
        let waits = waits.map(|(line, place)| line.waits(place) && line.ahead(place) < AHEAD);
        // one that tells nothing new did not wait
        let waits: Vec<bool> = waits
            .map(|waits| waits && self.has_news && is_idle)
            .collect();
        let is_waiting = waits.contains(&true);
        let last = self.lines.last().and_then(|line| line.parts.last());
        let wait = last.map_or(REST, |last| last.part.duration.max(REST * 2) / 2);
        let looked = self.looked.elapsed();
        let is_due = match self.next_part() {
            Some(left) => left.is_zero() && looked >= SOON,
            None => looked >= wait,
        };
        if !is_waiting && !is_due {
            return Ok(());
        }
        self.renew_manifest()?;
        self.has_news = false;
        for (at, waits) in waits.into_iter().enumerate() {
            if is_waiting && !waits {
                continue;
            }
            let told = self.load_more(at, waits)?;
            let end = |line: &Line| line.parts.last().map(Timed::end);
            let old = end(&self.lines[at]);
            if !renew(&mut self.lines[at], told) {
                self.offsets.clear();
            }
            self.has_news |= end(&self.lines[at]) != old;
        }
        self.renew_text(wait)?;
        self.looked = Instant::now();
        self.tell_live();
        Ok(())
    }

    /// The parts of a line there are now, or when it `waits`, as soon as there are more.
    fn load_more(&mut self, at: usize, waits: bool) -> Result<Told, Stop> {
        let line = &self.lines[at];
        let url = line.url.clone();
        if let Some(more) = line.more.as_ref().filter(|_| waits) {
            let mark = if url.contains('?') { '&' } else { '?' };
            let more = format!("{url}{mark}{more}");
            match self.once(|player| player.load_told(&more)) {
                Err(Stop::Failed(_)) => {}
                done => return done,
            }
        }
        self.load_told(&url)
    }

    /// Loads the manifest again when that is due.
    fn renew_manifest(&mut self) -> Result<(), Stop> {
        let due = self.dash.as_ref().and_then(|dash| {
            let wait = dash.manifest.update?;
            let url = dash.manifest.location.as_ref().unwrap_or(&dash.url);
            (dash.loaded.elapsed() >= wait.max(REST)).then(|| url.clone())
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
            return Ok(Told::Timed(parts, is_over));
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
        let request = Request {
            url: place.url.clone(),
            range: place.range.clone(),
        };
        let data = self.ask(&request)?.data;
        self.unseal(place, data)
    }

    /// Decrypts `data` from `place`, when all of it is encrypted.
    fn unseal(&mut self, place: &Place, mut data: Vec<u8>) -> Result<Vec<u8>, Stop> {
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

fn nanos(time: Duration) -> i64 {
    i64::try_from(time.as_nanos()).unwrap_or(i64::MAX)
}

/// A line of the parts from the number `first` on. When there is no such part, it is the last ones.
fn line(url: String, told: Told, first: u64) -> Line {
    let media = match told {
        Told::Media(media) => media,
        Told::Timed(parts, is_over) => return Line::new(url, parts, is_over),
    };
    let has_first = numbers(&media).any(|number| number == first);
    let first = if has_first && !media.is_over {
        first
    } else {
        first_of(&media)
    };
    let mut line = Line::new(url, timed(&media, first, Duration::ZERO), media.is_over);
    line.more = more(&media);
    line
}

/// What asks for a playlist with one more part or piece than `media`.
fn more(media: &Media) -> Option<String> {
    let (number, pieces) = unfinished(media).filter(|_| media.can_wait && !media.is_over)?;
    Some(if media.pieces.is_empty() {
        format!("_HLS_msn={number}")
    } else {
        format!("_HLS_msn={number}&_HLS_part={pieces}")
    })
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
    line.more = more(&media);
    let first = numbers(&media).next().unwrap_or(0);
    let known = |number: u64| {
        let mut old = line.parts.iter();
        let old = old.find(|old| old.part.number == number)?;
        Some((number, old.start))
    };
    let anchor = if media.is_over && line.is_whole {
        // it has all from the start, but the numbers can be others
        Some((first, Duration::ZERO))
    } else {
        numbers(&media).find_map(known)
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
