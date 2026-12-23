//! The sound of a video file, which its picture follows.

use std::time::Duration;

use super::Origin;
use crate::sound::{Playback, Sound};

/// How far the sound may run ahead of a picture that is late, or not drawn.
const LEAD: Duration = Duration::from_millis(250);

pub(super) struct Track(Playback);

impl Track {
    /// The sound of `origin`, standing at its start, when there is one that plays.
    pub(super) fn open(origin: &Origin) -> Option<Self> {
        let sound = match origin {
            Origin::Path(path) => Sound::from_path(path),
            Origin::Bytes(bytes) => Sound::from_bytes(bytes.clone()),
            Origin::Source(_) => return None,
        };
        sound.ok().map(|sound| Self(sound.prepare()))
    }

    /// The time in the file of what is heard, until it is over.
    pub(super) fn position(&self) -> Option<Duration> {
        (!self.0.is_ended()).then(|| self.0.position())
    }

    pub(super) fn run(&self) {
        // one that is over stays so
        if self.0.is_paused() && !self.0.is_ended() {
            self.0.play();
        }
    }

    pub(super) fn hold(&self) {
        self.0.pause();
    }

    /// Stops it when it is too far ahead of `time`.
    pub(super) fn hold_after(&self, time: Duration) {
        if self.position().is_some_and(|at| at > time + LEAD) {
            self.hold();
        }
    }

    pub(super) fn seek(&self, time: Duration) {
        self.0.seek(time);
    }

    pub(super) fn set_volume(&self, volume: f32) {
        self.0.set_volume(volume);
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        self.0.stop();
    }
}
