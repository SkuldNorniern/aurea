//! The sound of a video file, which its picture follows.

use std::sync::Arc;
use std::time::Duration;

use super::Origin;
use super::file::Place;
use crate::media::{self, MediaSource};
use crate::sound::{Playback, Sound};

/// How far the sound may run ahead of a picture that is late, or not drawn.
const LEAD: Duration = Duration::from_millis(250);

/// What the app gives for the sound.
pub(super) type Given = Sound;

pub(super) struct Track(Playback);

impl Track {
    /// The sound the app gave, or that of `origin` when there is one that plays. It stands at its
    /// start.
    pub(super) fn open(given: Option<Given>, origin: &Origin) -> Option<Self> {
        if let Some(sound) = given {
            return Some(Self(sound.looping(false).prepare()));
        }
        match origin {
            Origin::File(file) => Self::of_file(file, 0),
            Origin::Source(_) | Origin::Media(_) => None,
        }
    }

    /// The sound of a file, `index` counting its tracks of sound.
    pub(super) fn of_file(file: &Place, index: usize) -> Option<Self> {
        let sound = match file {
            Place::Path(path) => Sound::from_path(path),
            Place::Bytes(bytes) => Sound::from_bytes(Arc::clone(bytes)),
        };
        let sound = sound.and_then(|sound| {
            if index == 0 {
                Ok(sound)
            } else {
                sound.track(index)
            }
        });
        sound.ok().map(|sound| Self(sound.prepare()))
    }

    /// The sound of a stream, once it has some.
    pub(super) fn of(source: &MediaSource) -> Option<Self> {
        let has_sound = source.has(media::Track::Sound);
        has_sound.then(|| Self(Sound::from_media(source).prepare()))
    }

    /// Whether it is silent until more of it comes.
    pub(super) fn is_waiting(&self) -> bool {
        self.0.is_waiting()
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
