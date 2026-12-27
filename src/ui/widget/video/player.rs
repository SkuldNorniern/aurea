//! What a [`Video`](super::Video) plays: a worker that decodes a few frames ahead, and the clock
//! they are shown by.

use std::collections::VecDeque;
use std::mem::take;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use super::VideoPicture;
use super::file::Place;
use super::frames::Frames;
use super::packets::Next;
use super::sound::Track;
use crate::AureaError;
use crate::media::{MediaSource, Subtitles, Tracks};
use crate::task::WakeHandle;

/// Frames kept, the one shown among them.
const QUEUE: usize = 5;
/// How long a frame stays when no other tells.
const FRAME: Duration = Duration::from_millis(33);
/// How often the worker looks after the sound.
const WATCH: Duration = Duration::from_millis(100);

/// Less than any frame stays.
const TICK: Duration = Duration::from_nanos(1);

struct Queued {
    /// When it shows, on the clock. This runs on over a loop, unlike the time in the file.
    at: Duration,
    /// When it shows, in the file.
    time: Duration,
    picture: VideoPicture,
}

impl Queued {
    /// Whether it is the first of another play of the file, and `before` the last of this one.
    fn starts_over(&self, before: &Self) -> bool {
        self.time < before.time
    }
}

pub(super) struct State {
    pub(super) opened: bool,
    pub(super) error: Option<AureaError>,
    pub(super) duration: Option<Duration>,
    pub(super) quarter_turns: u8,
    pub(super) paused: bool,
    pub(super) wake: Option<WakeHandle>,
    pub(super) looping: bool,
    /// The frame shown, then the ones after it.
    queue: VecDeque<Queued>,
    /// The clock at `since`, or where it stands.
    clock: Duration,
    since: Option<Instant>,
    /// The clock when the last frame is over, once that frame is decoded.
    end: Option<Duration>,
    /// A seek the worker has not begun.
    seek: Option<Duration>,
    /// Whether the queue is from before a seek.
    stale: bool,
    /// Whether the renderer takes RGBA only.
    converts: bool,
    /// Whether the last draw had no next frame to wait for.
    waiting: bool,
    closed: bool,
    /// Whether the next frame has not come to the app, and whether something came since the worker
    /// asked for it.
    starved: bool,
    arrived: bool,
    /// The sound of the file, when it has one.
    pub(super) track: Option<Track>,
    volume: f32,
    /// What there is to choose from in the file.
    pub(super) tracks: Tracks,
    pub(super) choice: Choice,
    /// Those of the app or of a track of the file. Without them it shows what a stream has.
    subtitles: Option<Arc<Subtitles>>,
}

/// The tracks that were picked.
#[derive(Default)]
pub(super) struct Choice {
    pub(super) sound: usize,
    pub(super) subtitles: Option<usize>,
    /// Whether the worker has not begun with each.
    is_sound_new: bool,
    is_text_new: bool,
    /// Whether the subtitles are still being read.
    is_reading: bool,
}

/// What a draw needs.
pub(super) struct Look {
    pub(super) picture: Option<VideoPicture>,
    /// How long until the next one, `None` when there is nothing to wait for.
    pub(super) next: Option<Duration>,
    /// Whether the next frame, or the subtitles, are still being decoded.
    pub(super) waiting: bool,
    /// Where it is in the file, and what is told there.
    pub(super) position: Duration,
    pub(super) subtitles: Arc<Subtitles>,
}

impl State {
    fn new() -> Self {
        Self {
            opened: false,
            error: None,
            duration: None,
            quarter_turns: 0,
            paused: false,
            wake: None,
            looping: false,
            queue: VecDeque::new(),
            clock: Duration::ZERO,
            since: None,
            end: None,
            seek: None,
            stale: false,
            converts: false,
            waiting: false,
            closed: false,
            starved: false,
            arrived: false,
            track: None,
            volume: 1.0,
            tracks: Tracks::default(),
            choice: Choice::default(),
            subtitles: None,
        }
    }

    pub(super) fn picture(&self) -> Option<&VideoPicture> {
        self.queue.front().map(|front| &front.picture)
    }

    /// Whether the frame shown is the one of the clock, not one from before a seek.
    fn has_frame(&self) -> bool {
        !self.stale && !self.queue.is_empty()
    }

    pub(super) fn is_ended(&self) -> bool {
        self.end.is_some_and(|end| self.clock >= end)
    }

    /// Whether it stands still until more of it comes.
    pub(super) fn is_waiting(&self) -> bool {
        let is_silent = self.track.as_ref().is_some_and(Track::is_waiting);
        let is_open = self.error.is_none() && self.end.is_none();
        is_open && (self.starved && self.queue.len() <= 1 || is_silent)
    }

    #[cfg(test)]
    pub(super) fn is_seeking(&self) -> bool {
        self.stale
    }

    /// Whether the worker has nothing left to do.
    #[cfg(test)]
    pub(super) fn is_full(&self) -> bool {
        !self.stale && (self.end.is_some() || self.queue.len() >= QUEUE)
    }

    /// The time in the file.
    pub(super) fn position(&self) -> Duration {
        let position = self.time();
        self.duration.map_or(position, |end| position.min(end))
    }

    fn time(&self) -> Duration {
        match self.queue.front() {
            Some(front) if !self.stale => front.time + self.clock.saturating_sub(front.at),
            _ => self.clock,
        }
    }

    pub(super) fn volume(&self) -> f32 {
        self.volume
    }

    pub(super) fn set_volume(&mut self, volume: f32) {
        self.volume = volume.max(0.0);
        if let Some(track) = &self.track {
            track.set_volume(self.volume);
        }
    }

    pub(super) fn pick_sound(&mut self, index: usize) {
        self.choice.is_sound_new |= self.choice.sound != index;
        self.choice.sound = index;
    }

    /// Shows the subtitles of a track of the file, once they are read.
    pub(super) fn pick_subtitles(&mut self, index: Option<usize>) {
        self.set_subtitles(Subtitles::default());
        self.choice.subtitles = index;
        self.choice.is_text_new = index.is_some();
    }

    pub(super) fn set_subtitles(&mut self, subtitles: Subtitles) {
        self.subtitles = (!subtitles.cues().is_empty()).then(|| Arc::new(subtitles));
        self.choice.subtitles = None;
        self.choice.is_text_new = false;
        self.choice.is_reading = false;
    }

    /// Starts or stops the sound with the picture.
    fn lead(&self, runs: bool) {
        let Some(track) = &self.track else {
            return;
        };
        if !runs || self.is_ended() {
            track.hold();
        } else if self.queue.len() > 1 || self.end.is_some() {
            track.run();
        }
    }

    /// Stops the sound when the picture does not follow: it is not drawn, or not decoded in time.
    fn watch(&self) {
        if let (Some(track), Some(front)) = (&self.track, self.queue.front()) {
            let stay = self.queue.get(1).map(|next| next.at - front.at);
            track.hold_after(self.time().max(front.time + stay.unwrap_or_default()));
        }
    }

    /// Moves the clock to `now`, at most to the last decoded frame, and drops the frames that are
    /// over. So a slow decoder slows the video, and a video that is not drawn stops.
    pub(super) fn advance(&mut self, now: Instant) {
        if let Some(since) = self.since {
            // with sound, on to what is heard
            let heard = self.track.as_ref().and_then(Track::position);
            let gone = heard.map_or_else(
                || now.saturating_duration_since(since),
                |heard| heard.saturating_sub(self.time()),
            );
            let clock = self.clock + gone;
            let last = self.queue.back().map_or(self.clock, |last| last.at);
            self.clock = clock.min(self.end.unwrap_or(last)).max(self.clock);
            self.since = Some(now);
        }
        if !self.stale {
            self.drop_over();
        }
    }

    fn is_next_due(&self) -> bool {
        self.queue.get(1).is_some_and(|next| next.at <= self.clock)
    }

    /// Drops the frames that are over. When it starts over, the sound does too.
    fn drop_over(&mut self) {
        while self.is_next_due() {
            let over = self.queue.pop_front();
            if let (Some(track), Some(over), Some(front)) = (&self.track, over, self.queue.front())
                && front.starts_over(&over)
            {
                track.seek(front.time);
            }
        }
    }

    /// Moves on to `now`, starting the clock when it stands, for a draw. `told` is what a stream has
    /// for subtitles.
    pub(super) fn look(&mut self, now: Instant, told: Option<Arc<Subtitles>>) -> Look {
        let runs = !self.paused && self.has_frame();
        if runs && self.since.is_none() {
            self.since = Some(now);
        }
        if let Some(VideoPicture::Yuv(image)) = self.picture() {
            // when the last draw had to convert it, the worker does the next ones
            self.converts = image.is_drawn_as_image();
        }
        self.advance(now);
        self.lead(runs);
        self.watch();
        let until = self.queue.get(1).map(|next| next.at).or(self.end);
        let due = until.map(|at| at.saturating_sub(self.clock));
        let position = self.position();
        let subtitles = self.subtitles.clone().or(told).unwrap_or_default();
        let change = subtitles.change_after(position);
        let change = change.map(|at| at.saturating_sub(position));
        // a paused one still waits for its first frame, or the one a seek goes to
        self.waiting = self.end.is_none()
            && if runs {
                due.is_none()
            } else {
                !self.has_frame()
            };
        Look {
            picture: self.picture().cloned(),
            next: due
                .filter(|due| runs && !due.is_zero())
                .map(|due| change.map_or(due, |change| due.min(change))),
            waiting: self.waiting || self.choice.is_reading,
            position,
            subtitles,
        }
    }

    pub(super) fn pause(&mut self, now: Instant) {
        self.advance(now);
        self.since = None;
        self.paused = true;
        self.lead(false);
    }

    pub(super) fn play(&mut self) {
        if self.is_ended() {
            self.seek(Duration::ZERO);
        }
        if let Some(at) = self.start_over_at()
            && self.clock + TICK >= at
        {
            self.clock = at;
        }
        self.paused = false;
    }

    pub(super) fn seek(&mut self, time: Duration) {
        // one that is over stands still, and so it does elsewhere
        self.paused |= self.is_ended();
        let time = self.duration.map_or(time, |end| time.min(end));
        self.since = None;
        if !self.seek_in_queue(time) {
            self.clock = time;
            self.end = None;
            self.starved = false;
            self.seek = Some(time);
            // the frame shown stays until the first one from there
            self.queue.truncate(1);
            self.stale = true;
        }
        if let Some(track) = &self.track {
            // it goes on with the first frame from there
            track.hold();
            track.seek(time);
        }
    }

    /// Goes to `time` when the frame there is in the queue.
    fn seek_in_queue(&mut self, time: Duration) -> bool {
        let is_early = self.queue.front().is_none_or(|front| time < front.time);
        if self.stale || is_early {
            return false;
        }
        let pairs = self.queue.iter().zip(self.queue.iter().skip(1));
        let over = pairs.take_while(|(frame, next)| !next.starts_over(frame) && next.time <= time);
        let over = over.count();
        let until = self.queue.get(over + 1).map(|next| next.at).or(self.end);
        if until.is_none() && !self.is_near_last(time) {
            return false;
        }
        self.queue.drain(..over);
        if let Some(front) = self.queue.front() {
            self.clock = front.at + (time - front.time);
        }
        if let Some(until) = until {
            self.stop_before_next(until);
        }
        true
    }

    /// Whether the last frame of the queue likely shows at `time`. If not, the next ones come soon.
    fn is_near_last(&self, time: Duration) -> bool {
        let mut frames = self.queue.iter().rev();
        let Some(last) = frames.next() else {
            return false;
        };
        let stay = frames.next().map_or(Duration::ZERO, |one| last.at - one.at);
        time <= last.time + stay
    }

    /// When the next frame shows, if it is the first of another play of the file.
    fn start_over_at(&self) -> Option<Duration> {
        let next = self.queue.get(1)?;
        next.starts_over(self.queue.front()?).then_some(next.at)
    }

    /// Keeps the clock from the next frame, which shows at `at`.
    fn stop_before_next(&mut self, at: Duration) {
        self.clock = self.clock.min(at.saturating_sub(TICK));
    }
}

pub(super) struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// What the worker does next.
enum Job {
    Seek(Duration),
    Sound(usize),
    Subtitles(usize),
    Frame,
    Close,
}

/// Whether the source goes on.
enum Step {
    More,
    /// Its next frame has not come yet.
    Waiting,
    /// It ended with this frame over, on the clock.
    Over(Duration),
}

impl Shared {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State::new()),
            changed: Condvar::new(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the worker the state changed.
    pub(super) fn notify(&self) {
        self.changed.notify_all();
    }

    pub(super) fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.track = None;
        state.queue.clear();
        drop(state);
        self.notify();
    }

    pub(super) fn fail(&self, error: AureaError) {
        let mut state = self.lock();
        state.error = Some(error);
        wake(&mut state, true);
    }

    fn job(&self) -> Job {
        let mut state = self.lock();
        loop {
            if state.closed {
                return Job::Close;
            }
            if take(&mut state.choice.is_sound_new) {
                return Job::Sound(state.choice.sound);
            }
            if take(&mut state.choice.is_text_new)
                && let Some(index) = state.choice.subtitles
            {
                state.choice.is_reading = true;
                return Job::Subtitles(index);
            }
            if let Some(time) = state.seek.take() {
                return Job::Seek(time);
            }
            let room = state.stale || state.queue.len() < QUEUE;
            if room && state.end.is_none() && !state.starved {
                return Job::Frame;
            }
            if state.track.is_some() && state.since.is_some() {
                state.watch();
                let waited = self.changed.wait_timeout(state, WATCH);
                state = waited.unwrap_or_else(PoisonError::into_inner).0;
            } else {
                let waited = self.changed.wait(state);
                state = waited.unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    /// Adds a frame to the queue. `is_first` of those from where a seek went.
    fn push(&self, frame: Queued, is_first: bool) {
        let mut state = self.lock();
        let is_late = state.seek.is_some();
        if is_late && !is_first {
            return;
        }
        if state.stale {
            state.queue.clear();
            // shows until the one of the next seek
            state.stale = is_late;
        }
        state.queue.push_back(frame);
        // after a seek, the frames before the one asked for
        while state.is_next_due() && state.start_over_at().is_none() {
            state.queue.pop_front();
        }
        if let Some(at) = state.start_over_at()
            && state.is_next_due()
        {
            if state.paused {
                // it stays on its last frame until it plays
                state.stop_before_next(at);
            } else {
                state.drop_over();
            }
        }
        wake(&mut state, false);
    }

    fn end(&self, at: Duration) {
        let mut state = self.lock();
        if state.seek.is_none() {
            state.stale = false;
            state.end = Some(at.max(state.clock));
            wake(&mut state, true);
        }
    }

    /// Has the picture follow `track`.
    fn join(&self, track: Track) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        // a seek may have come before
        let time = state.time();
        if !time.is_zero() {
            track.seek(time);
        }
        state.track = Some(track);
        let volume = state.volume;
        state.set_volume(volume);
    }

    /// Reads a track of subtitles on a thread of its own: in WebM they are all over the file.
    fn read_subtitles(self: &Arc<Self>, file: Place, index: usize) {
        let shared = Arc::clone(self);
        let read = move || {
            let input = file.open().ok();
            let read = input.and_then(|input| Subtitles::from_file(input, index).ok());
            let mut state = shared.lock();
            // another may be picked by now
            if state.choice.subtitles == Some(index) && !state.choice.is_text_new {
                state.subtitles = read.map(Arc::new);
                state.choice.is_reading = false;
                wake(&mut state, true);
            }
        };
        let thread = thread::Builder::new().name("aurea-subtitles".into());
        if thread.spawn(read).is_err() {
            self.lock().choice.is_reading = false;
        }
    }

    /// Plays `frames` until the handle is gone, with `track` or the sound that `media` gets, and
    /// the tracks that are picked of `file`. Runs on a thread of its own.
    pub(super) fn run(
        self: &Arc<Self>,
        mut frames: Box<dyn Frames>,
        track: Option<Track>,
        mut media: Option<MediaSource>,
        file: Option<Place>,
    ) {
        if let Some(track) = track {
            self.join(track);
        }
        let waker = Waker::from(Arc::clone(self));
        let mut reel = Reel::default();
        loop {
            {
                let mut state = self.lock();
                state.opened = true;
                state.duration = frames.duration();
                state.quarter_turns = frames.quarter_turns() % 4;
            }
            if let Some(track) = media.as_ref().and_then(Track::of) {
                media = None;
                self.join(track);
            }
            match self.job() {
                Job::Close => return,
                Job::Sound(index) => {
                    let track = file.as_ref().and_then(|file| Track::of_file(file, index));
                    if let Some(track) = track {
                        self.join(track);
                    }
                }
                Job::Subtitles(index) => match file.clone() {
                    Some(file) => self.read_subtitles(file, index),
                    None => self.lock().choice.is_reading = false,
                },
                Job::Seek(time) => {
                    reel = Reel::default();
                    if let Err(error) = frames.seek(time) {
                        return self.fail(error);
                    }
                }
                Job::Frame => match reel.step(self, &mut *frames, &waker) {
                    Ok(Step::More) => {}
                    Ok(Step::Waiting) => self.starve(),
                    Ok(Step::Over(at)) => self.end(at),
                    Err(error) => return self.fail(error),
                },
            }
        }
    }

    /// The worker waits until something comes, unless it did by now.
    fn starve(&self) {
        let mut state = self.lock();
        state.starved = !state.arrived;
    }
}

impl Wake for Shared {
    /// Something came for the source.
    fn wake(self: Arc<Self>) {
        let mut state = self.lock();
        state.arrived = true;
        state.starved = false;
        // it can be subtitles for the picture that stands
        if state.paused {
            wake(&mut state, true);
        }
        drop(state);
        self.notify();
    }
}

/// Wakes the canvas when a draw waits for this, or `always`.
fn wake(state: &mut State, always: bool) {
    if (state.waiting || always)
        && let Some(wake) = state.wake
    {
        state.waiting = false;
        wake.wake();
    }
}

/// Where the worker is on the clock.
#[derive(Default)]
struct Reel {
    /// The clock when this play of the file started.
    start: Duration,
    /// The clock of the last frame, and how long the one before it stayed.
    last: Option<Duration>,
    stay: Option<Duration>,
    /// Whether this play of the file had a frame.
    any: bool,
}

impl Reel {
    fn step(
        &mut self,
        shared: &Shared,
        frames: &mut dyn Frames,
        waker: &Waker,
    ) -> Result<Step, AureaError> {
        shared.lock().arrived = false;
        let frame = match frames.next(waker) {
            Ok(Next::Some(frame)) => Some(frame),
            Ok(Next::Waiting) => return Ok(Step::Waiting),
            Ok(Next::End) => None,
            // damaged later on: what was decoded plays
            Err(_) if self.any => None,
            Err(error) => return Err(error),
        };
        if let Some(frame) = frame {
            let is_first = self.last.is_none();
            let at = (self.start + frame.time).max(self.last.unwrap_or_default());
            self.stay = self.last.map(|last| at - last).or(self.stay);
            self.last = Some(at);
            self.any = true;
            if let VideoPicture::Yuv(image) = &frame.picture
                && shared.lock().converts
            {
                image.image()?;
            }
            let queued = Queued {
                at,
                time: frame.time,
                picture: frame.picture,
            };
            shared.push(queued, is_first);
            return Ok(Step::More);
        }
        let over = self.last.unwrap_or_default() + self.stay.unwrap_or(FRAME);
        if !(self.any && shared.lock().looping) {
            return Ok(Step::Over(over));
        }
        frames.seek(Duration::ZERO)?;
        self.start = over;
        self.any = false;
        Ok(Step::More)
    }
}
