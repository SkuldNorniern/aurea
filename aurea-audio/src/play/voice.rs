//! One sound being played: what is decoded of it, and where it is.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{Error, Frame, RATE};

/// The frames decoded ahead: a quarter of a second.
pub(super) const AHEAD: usize = RATE as usize / 4;

/// A place where the time of the sound does not go on from the frame before.
struct Mark {
    /// The number of the frame.
    at: u64,
    /// Its time in the sound.
    time: Duration,
}

pub(super) struct State {
    frames: VecDeque<Frame>,
    /// How many frames went to the device.
    taken: u64,
    /// How many are on their way there.
    leaving: u64,
    /// When the last one that went there is heard.
    heard: Instant,
    /// How many were heard already when that was found out.
    past: u64,
    marks: VecDeque<Mark>,
    pub(super) is_paused: bool,
    pub(super) is_looping: bool,
    pub(super) volume: f32,
    /// The volume by now, which follows the one asked for without a click.
    gain: f32,
    /// A jump the feeder has not made.
    seek: Option<Duration>,
    /// Whether no more frames come.
    is_over: bool,
    /// Whether the next ones have not come to the app yet.
    is_starved: bool,
    /// Ended for good.
    pub(super) is_closed: bool,
    /// Whether nobody holds it any more.
    pub(super) is_alone: bool,
    pub(super) error: Option<Error>,
    pub(super) duration: Option<Duration>,
    /// Whether the app writes its frames.
    pub(super) is_written: bool,
}

pub(super) struct Voice {
    state: Mutex<State>,
}

/// What a voice needs next.
pub(super) enum Job {
    Nothing,
    Seek(Duration),
    Frames,
}

fn time_of(frames: u64) -> Duration {
    let rate = u64::from(RATE);
    Duration::from_secs(frames / rate) + Duration::from_nanos(frames % rate * 1_000_000_000 / rate)
}

impl Voice {
    pub(super) fn new(volume: f32, is_looping: bool, duration: Option<Duration>) -> Self {
        let start = Mark {
            at: 0,
            time: Duration::ZERO,
        };
        Self {
            state: Mutex::new(State {
                frames: VecDeque::new(),
                taken: 0,
                leaving: 0,
                heard: Instant::now(),
                past: 0,
                marks: VecDeque::from([start]),
                is_paused: false,
                is_looping,
                volume,
                gain: volume,
                seek: None,
                is_over: false,
                is_starved: false,
                is_closed: false,
                is_alone: false,
                error: None,
                duration,
                is_written: false,
            }),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Whether it can be forgotten.
    pub(super) fn is_done(&self) -> bool {
        self.is_closed || self.is_alone && self.is_ended(Instant::now())
    }

    pub(super) fn job(&mut self) -> Job {
        if self.error.is_some() || self.is_written {
            return Job::Nothing;
        }
        if let Some(time) = self.seek.take() {
            // the frames after a jump take the place of those before
            self.frames.clear();
            self.marks.clear();
            self.mark(time);
            self.gain = 0.0;
            self.is_over = false;
            self.is_starved = false;
            return Job::Seek(time);
        }
        if self.is_over || self.frames.len() >= AHEAD {
            return Job::Nothing;
        }
        Job::Frames
    }

    /// The number of the next frame to be added.
    fn next(&self) -> u64 {
        self.taken + self.leaving + self.frames.len() as u64
    }

    /// The next frame added is the one at `time`.
    pub(super) fn mark(&mut self, time: Duration) {
        let at = self.next();
        self.marks.push_back(Mark { at, time });
    }

    /// Whether there were frames since the last such place.
    pub(super) fn has_frames(&self) -> bool {
        self.marks.back().is_some_and(|mark| mark.at < self.next())
    }

    /// Adds frames, unless a jump makes them useless.
    pub(super) fn add(&mut self, frames: &[Frame]) {
        self.is_starved = false;
        if self.seek.is_none() {
            self.frames.extend(frames);
        }
    }

    /// The next frames have not come yet.
    pub(super) fn starve(&mut self) {
        self.is_starved = true;
    }

    /// Whether it is silent until more comes.
    pub(super) fn is_waiting(&self) -> bool {
        self.is_starved && self.frames.is_empty()
    }

    pub(super) fn finish(&mut self) {
        self.is_over = self.seek.is_none();
    }

    pub(super) fn fail(&mut self, error: Error) {
        self.error = Some(error);
        self.is_over = true;
    }

    pub(super) fn queued(&self) -> usize {
        self.frames.len()
    }

    pub(super) fn seek(&mut self, time: Duration) {
        if !self.is_written {
            self.seek = Some(self.duration.map_or(time, |end| time.min(end)));
        }
    }

    /// Whether the device has to run for it.
    pub(super) fn is_heard(&self) -> bool {
        let is_silent = self.is_paused && (self.gain == 0.0 || self.taken == 0);
        !self.is_closed && !is_silent && !self.frames.is_empty()
    }

    /// Whether the feeder should look at it.
    pub(super) fn is_hungry(&self) -> bool {
        !self.is_over && !self.is_written && self.frames.len() < AHEAD / 2
    }

    pub(super) fn is_ended(&self, now: Instant) -> bool {
        self.is_over
            && self.seek.is_none()
            && self.frames.is_empty()
            && self.leaving == 0
            && now >= self.heard
    }

    /// Adds its next frames to `out`. [`sent`](Self::sent) follows when they are at the device.
    pub(super) fn mix(&mut self, out: &mut [Frame]) {
        if !self.is_heard() {
            return;
        }
        let target = if self.is_paused { 0.0 } else { self.volume };
        if self.taken == 0 {
            // the start is not to be faded
            self.gain = target;
        }
        let step = (target - self.gain) / out.len() as f32;
        let count = out.len().min(self.frames.len());
        for (out, frame) in out.iter_mut().zip(self.frames.drain(..count)) {
            self.gain += step;
            out[0] += frame[0] * self.gain;
            out[1] += frame[1] * self.gain;
        }
        self.gain = target;
        self.leaving = count as u64;
    }

    /// The frames mixed last are at the device `now`, and the last is heard at `heard`.
    pub(super) fn sent(&mut self, now: Instant, heard: Instant) {
        if self.leaving == 0 {
            return;
        }
        self.past = self.count_heard(now);
        self.taken += self.leaving;
        self.leaving = 0;
        self.heard = heard;
        while self.marks.get(1).is_some_and(|mark| mark.at <= self.past) {
            self.marks.pop_front();
        }
    }

    /// How many frames were heard.
    fn count_heard(&self, now: Instant) -> u64 {
        let ahead = self.heard.saturating_duration_since(now).as_nanos() * u128::from(RATE);
        let ahead = u64::try_from(ahead / 1_000_000_000).unwrap_or(u64::MAX);
        self.taken.saturating_sub(ahead).max(self.past)
    }

    /// The time in the sound of what is heard.
    pub(super) fn position(&self, now: Instant) -> Duration {
        if let Some(time) = self.seek {
            return time;
        }
        let heard = self.count_heard(now);
        let after = self.marks.partition_point(|mark| mark.at <= heard);
        self.marks
            .get(after.saturating_sub(1))
            .map_or(Duration::ZERO, |mark| {
                mark.time + time_of(heard.saturating_sub(mark.at))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Plays 10 ms, the last of which is heard after `delay`.
    fn play(state: &mut State, now: Instant, delay: Duration) -> Vec<Frame> {
        let mut out = vec![[0.0; 2]; 480];
        state.mix(&mut out);
        state.sent(now, now + delay);
        out
    }

    #[test]
    fn the_position_is_that_of_what_is_heard() {
        let voice = Voice::new(1.0, false, None);
        let mut state = voice.lock();
        let now = Instant::now();
        state.add(&[[0.5; 2]; 4800]);
        play(&mut state, now, MS * 30);
        assert_eq!(state.position(now), Duration::ZERO);
        play(&mut state, now, MS * 15);
        assert_eq!(state.position(now), MS * 5);
        assert_eq!(state.position(now + MS * 100), MS * 20);
        // the device ran dry, and what was heard stays so
        play(&mut state, now + MS * 100, MS * 50);
        assert_eq!(state.position(now + MS * 100), MS * 20);
        assert_eq!(state.position(now + MS * 145), MS * 25);
    }

    #[test]
    fn the_position_follows_jumps_and_loops() {
        let voice = Voice::new(1.0, false, None);
        let mut state = voice.lock();
        let now = Instant::now();
        state.add(&[[0.5; 2]; 4800]);
        play(&mut state, now, MS * 30);
        // a jump shows at once, and the frames from before it are gone
        state.seek(MS * 700);
        assert_eq!(state.position(now), MS * 700);
        assert!(matches!(state.job(), Job::Seek(_)));
        state.add(&[[0.5; 2]; 480]);
        assert_eq!(state.position(now), MS * 700);
        play(&mut state, now, Duration::ZERO);
        assert_eq!(state.position(now), MS * 710);
        // over a loop the time starts again
        state.mark(Duration::ZERO);
        state.add(&[[0.5; 2]; 480]);
        play(&mut state, now, MS * 5);
        assert_eq!(state.position(now + MS * 5), MS * 10);
        assert_eq!(state.position(now), MS * 5);
    }

    #[test]
    fn a_pause_fades_and_keeps_the_place() {
        let voice = Voice::new(1.0, false, None);
        let mut state = voice.lock();
        let now = Instant::now();
        state.add(&[[1.0; 2]; 4800]);
        assert!(
            play(&mut state, now, Duration::ZERO)
                .iter()
                .all(|frame| *frame == [1.0; 2])
        );
        state.is_paused = true;
        let fade = play(&mut state, now, Duration::ZERO);
        assert!(fade.is_sorted_by(|a, b| a[0] > b[0]) && fade[479][0].abs() < 1e-3);
        assert!(!state.is_heard());
        assert_eq!(state.position(now), MS * 20);
        state.is_paused = false;
        assert!(play(&mut state, now, Duration::ZERO).is_sorted_by(|a, b| a[0] < b[0]));
    }

    #[test]
    fn it_ends_when_the_last_frame_is_heard() {
        let voice = Voice::new(1.0, false, None);
        let mut state = voice.lock();
        let now = Instant::now();
        state.add(&[[1.0; 2]; 100]);
        state.finish();
        assert!(!state.is_ended(now));
        play(&mut state, now, MS * 20);
        assert!(!state.is_ended(now));
        assert!(state.is_ended(now + MS * 20));
        state.seek(Duration::ZERO);
        assert!(!state.is_ended(now + MS * 20));
    }
}
