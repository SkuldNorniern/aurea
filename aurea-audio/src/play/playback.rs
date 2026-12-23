//! A sound while it plays.

use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::feed::Origin;
use super::voice::Voice;
use super::{Error, engine};

/// Lets the voice go when the last [`Playback`] of it is dropped.
struct Handle {
    voice: Arc<Voice>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        let mut state = self.voice.lock();
        state.is_alone = true;
        // nobody can play it on
        state.is_closed |= state.is_paused;
        drop(state);
        engine::get().stir();
    }
}

/// A sound being played. Clones are the same one, and it plays on when all are dropped: only a
/// paused one ends then.
#[derive(Clone)]
pub struct Playback {
    handle: Arc<Handle>,
}

impl Debug for Playback {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Playback")
            .field("position", &self.position())
            .field("is_paused", &self.is_paused())
            .field("is_ended", &self.is_ended())
            .finish_non_exhaustive()
    }
}

impl Playback {
    pub(super) fn start(origin: Origin, voice: Voice) -> Self {
        let voice = Arc::new(voice);
        engine::get().add(Arc::clone(&voice), Some(origin));
        Self {
            handle: Arc::new(Handle { voice }),
        }
    }

    /// One the app writes the frames of.
    pub(super) fn written() -> Self {
        let voice = Arc::new(Voice::new(1.0, false, None));
        voice.lock().is_written = true;
        engine::get().add(Arc::clone(&voice), None);
        Self {
            handle: Arc::new(Handle { voice }),
        }
    }

    pub(super) fn voice(&self) -> &Voice {
        &self.handle.voice
    }

    /// Stops it where it is.
    pub fn pause(&self) {
        self.voice().lock().is_paused = true;
    }

    /// Plays it on from where it stopped, or from the start when it is over.
    pub fn play(&self) {
        let mut state = self.voice().lock();
        state.is_paused = false;
        if state.is_ended(Instant::now()) {
            state.seek(Duration::ZERO);
        }
        drop(state);
        engine::get().stir();
    }

    /// Ends it for good.
    pub fn stop(&self) {
        self.voice().lock().is_closed = true;
        engine::get().stir();
    }

    /// Goes to `time`, or to the end when that is earlier. A [`Stream`](super::Stream) has no
    /// other place to go to.
    pub fn seek(&self, time: Duration) {
        self.voice().lock().seek(time);
        engine::get().stir();
    }

    /// Makes it louder or quieter: 1 is as loud as the file.
    pub fn set_volume(&self, volume: f32) {
        self.voice().lock().volume = volume.max(0.0);
    }

    /// How loud it is.
    #[must_use]
    pub fn volume(&self) -> f32 {
        self.voice().lock().volume
    }

    /// Whether it starts over the next time it is at its end.
    pub fn set_looping(&self, looping: bool) {
        self.voice().lock().is_looping = looping;
    }

    /// Whether [`pause`](Self::pause) stopped it.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.voice().lock().is_paused
    }

    /// Whether it is silent because its `MediaSource` lacks the next part.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        self.voice().lock().is_waiting()
    }

    /// Whether it is over, stopped, or [failed](Self::error).
    #[must_use]
    pub fn is_ended(&self) -> bool {
        let state = self.voice().lock();
        state.is_closed || state.is_ended(Instant::now())
    }

    /// The time in the sound of what is heard now.
    #[must_use]
    pub fn position(&self) -> Duration {
        self.voice().lock().position(Instant::now())
    }

    /// How long the sound is, when known.
    #[must_use]
    pub fn duration(&self) -> Option<Duration> {
        self.voice().lock().duration
    }

    /// Why it stopped early.
    #[must_use]
    pub fn error(&self) -> Option<Error> {
        self.voice().lock().error.clone()
    }
}
