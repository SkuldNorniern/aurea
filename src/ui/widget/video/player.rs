//! What a [`Video`](super::Video) plays: a worker that decodes a few frames ahead, and the clock
//! they are shown by.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::sound::Track;
use super::{VideoPicture, VideoSource};
use crate::AureaError;
use crate::task::WakeHandle;

/// Frames kept, the one shown among them.
const QUEUE: usize = 5;
/// How long a frame stays when no other tells.
const FRAME: Duration = Duration::from_millis(33);
/// How often the worker looks after the sound.
const WATCH: Duration = Duration::from_millis(100);

struct Queued {
    /// When it shows, on the clock. This runs on over a loop, unlike the time in the file.
    at: Duration,
    /// When it shows, in the file.
    time: Duration,
    picture: VideoPicture,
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
    /// The sound of the file, when it has one.
    pub(super) track: Option<Track>,
    volume: f32,
}

/// What a draw needs.
pub(super) struct Look {
    pub(super) picture: Option<VideoPicture>,
    /// How long until the next one, `None` when there is nothing to wait for.
    pub(super) next: Option<Duration>,
    /// Whether the next frame is still being decoded.
    pub(super) waiting: bool,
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
            track: None,
            volume: 1.0,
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
        while !self.stale && self.queue.get(1).is_some_and(|next| next.at <= self.clock) {
            let over = self.queue.pop_front().map(|over| over.time);
            let front = self.queue.front().map(|front| front.time);
            if let (Some(track), Some(time)) = (&self.track, front)
                && over > front
            {
                // it started over
                track.seek(time);
            }
        }
    }

    /// Moves on to `now`, starting the clock when it stands, for a draw.
    pub(super) fn look(&mut self, now: Instant) -> Look {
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
        // a paused one still waits for its first frame, or the one a seek goes to
        self.waiting = self.end.is_none()
            && if runs {
                due.is_none()
            } else {
                !self.has_frame()
            };
        Look {
            picture: self.picture().cloned(),
            next: due.filter(|due| runs && !due.is_zero()),
            waiting: self.waiting,
        }
    }

    pub(super) fn pause(&mut self, now: Instant) {
        self.advance(now);
        self.since = None;
        self.paused = true;
        self.lead(false);
    }

    pub(super) fn play(&mut self) {
        self.paused = false;
        if self.is_ended() {
            self.seek(Duration::ZERO);
        }
    }

    pub(super) fn seek(&mut self, time: Duration) {
        self.clock = self.duration.map_or(time, |end| time.min(end));
        self.since = None;
        self.end = None;
        self.seek = Some(self.clock);
        // the frame shown stays until the first one from there
        self.queue.truncate(1);
        self.stale = true;
        if let Some(track) = &self.track {
            // it goes on with the first frame from there
            track.hold();
            track.seek(self.clock);
        }
    }
}

pub(super) struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// What the worker does next.
enum Job {
    Seek(Duration),
    Frame,
    Close,
}

/// Whether the source goes on.
enum Step {
    More,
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
            if let Some(time) = state.seek.take() {
                return Job::Seek(time);
            }
            let room = state.stale || state.queue.len() < QUEUE;
            if room && state.end.is_none() {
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

    fn push(&self, frame: Queued) {
        let mut state = self.lock();
        if state.seek.is_some() {
            return;
        }
        if state.stale {
            state.queue.clear();
            state.stale = false;
        }
        state.queue.push_back(frame);
        // after a seek, the frames before the one asked for
        while state
            .queue
            .get(1)
            .is_some_and(|next| next.at <= state.clock)
        {
            state.queue.pop_front();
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

    /// Plays `source` until the handle is gone. Runs on a thread of its own.
    pub(super) fn run(self: &Arc<Self>, mut source: Box<dyn VideoSource>, track: Option<Track>) {
        {
            let mut state = self.lock();
            state.opened = true;
            state.duration = source.duration();
            state.quarter_turns = source.quarter_turns() % 4;
            if !state.closed {
                state.track = track;
                let volume = state.volume;
                state.set_volume(volume);
                // a seek may have come before
                let clock = state.clock;
                if let Some(track) = state.track.as_ref().filter(|_| !clock.is_zero()) {
                    track.seek(clock);
                }
            }
        }
        let mut reel = Reel::default();
        loop {
            match self.job() {
                Job::Close => return,
                Job::Seek(time) => {
                    reel = Reel::default();
                    if let Err(error) = source.seek(time) {
                        return self.fail(error);
                    }
                }
                Job::Frame => match reel.step(self, &mut *source) {
                    Ok(Step::More) => {}
                    Ok(Step::Over(at)) => self.end(at),
                    Err(error) => return self.fail(error),
                },
            }
        }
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
    fn step(&mut self, shared: &Shared, source: &mut dyn VideoSource) -> Result<Step, AureaError> {
        let frame = match source.next_frame() {
            Ok(frame) => frame,
            // damaged later on: what was decoded plays
            Err(_) if self.any => None,
            Err(error) => return Err(error),
        };
        if let Some(frame) = frame {
            let at = (self.start + frame.time).max(self.last.unwrap_or_default());
            self.stay = self.last.map(|last| at - last).or(self.stay);
            self.last = Some(at);
            self.any = true;
            if let VideoPicture::Yuv(image) = &frame.picture
                && shared.lock().converts
            {
                image.image()?;
            }
            shared.push(Queued {
                at,
                time: frame.time,
                picture: frame.picture,
            });
            return Ok(Step::More);
        }
        let over = self.last.unwrap_or_default() + self.stay.unwrap_or(FRAME);
        if !(self.any && shared.lock().looping) {
            return Ok(Step::Over(over));
        }
        source.seek(Duration::ZERO)?;
        self.start = over;
        self.any = false;
        Ok(Step::More)
    }
}
