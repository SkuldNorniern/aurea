//! Two threads for all voices. The feeder decodes ahead, and the mixer keeps the device going,
//! which it opens for the first sound and closes when there is none.

use std::mem::take;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use super::device::Device;
use super::feed::{Feed, Origin, Part};
use super::voice::{Job, Voice};
use super::{Error, Frame, RATE};

/// The frames mixed at once: 10 ms.
const PART: usize = RATE as usize / 100;

const PART_TIME: Duration = Duration::from_millis(10);

/// How long the device goes on without a sound.
const REST: Duration = Duration::from_secs(2);

struct Room {
    /// Every voice, with where its frames come from until the feeder has it.
    voices: Vec<Arc<Voice>>,
    new: Vec<(Arc<Voice>, Origin)>,
    volume: f32,
    /// Something changed for the feeder, or for the mixer.
    is_hungry: bool,
    is_stirred: bool,
}

pub(super) struct Engine {
    room: Mutex<Room>,
    feeder: Condvar,
    mixer: Condvar,
}

/// The engine, started with the first call.
pub(super) fn get() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();
    let engine = ENGINE.get_or_init(|| Engine {
        room: Mutex::new(Room {
            voices: Vec::new(),
            new: Vec::new(),
            volume: 1.0,
            is_hungry: false,
            is_stirred: false,
        }),
        feeder: Condvar::new(),
        mixer: Condvar::new(),
    });
    STARTED.get_or_init(|| {
        // without a thread sound is silent, and nothing else is lost
        let _ = thread::Builder::new()
            .name("aurea-sound-feed".into())
            .spawn(|| engine.feed());
        let _ = thread::Builder::new()
            .name("aurea-sound".into())
            .spawn(|| engine.mix());
    });
    engine
}

/// Has the feeder look again, when a stream got a part.
struct Stir;

impl Wake for Stir {
    fn wake(self: Arc<Self>) {
        get().stir();
    }
}

impl Engine {
    fn lock(&self) -> MutexGuard<'_, Room> {
        self.room.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn volume(&self) -> f32 {
        self.lock().volume
    }

    pub(super) fn set_volume(&self, volume: f32) {
        self.lock().volume = volume.max(0.0);
    }

    /// Plays `voice`, with the frames of `origin` or those the app writes.
    pub(super) fn add(&self, voice: Arc<Voice>, origin: Option<Origin>) {
        let mut room = self.lock();
        room.voices.push(Arc::clone(&voice));
        if let Some(origin) = origin {
            room.new.push((voice, origin));
        }
        drop(room);
        self.stir();
    }

    /// Looks at all voices again after a change to one.
    pub(super) fn stir(&self) {
        let mut room = self.lock();
        (room.is_hungry, room.is_stirred) = (true, true);
        self.feeder.notify_one();
        self.mixer.notify_one();
    }

    fn feed(&self) {
        let mut fed: Vec<(Arc<Voice>, Feed)> = Vec::new();
        let mut frames = Vec::new();
        let waker = Waker::from(Arc::new(Stir));
        loop {
            fed.retain(|(voice, _)| !voice.lock().is_done());
            let mut is_working = false;
            for (voice, feed) in &mut fed {
                is_working |= step(voice, feed, &waker, &mut frames);
            }
            let mut room = self.lock();
            if is_working {
                room.is_stirred = true;
                self.mixer.notify_one();
            } else {
                room.voices.retain(|voice| !voice.lock().is_done());
                while !room.is_hungry {
                    let waited = self.feeder.wait(room);
                    room = waited.unwrap_or_else(PoisonError::into_inner);
                }
            }
            room.is_hungry = false;
            let new = take(&mut room.new);
            drop(room);
            for (voice, origin) in new {
                match origin.open() {
                    Ok(feed) => fed.push((voice, feed)),
                    Err(error) => voice.lock().fail(error),
                }
            }
        }
    }

    fn mix(&self) {
        let mut device = None;
        let mut rested = Duration::ZERO;
        let mut loud = 1.0;
        let mut frames = [[0.0; 2]; PART];
        loop {
            let mut room = self.lock();
            if rested >= REST {
                device = None;
                // voices that ended can be forgotten now
                room.is_hungry = true;
                self.feeder.notify_one();
                while !room.is_stirred {
                    let waited = self.mixer.wait(room);
                    room = waited.unwrap_or_else(PoisonError::into_inner);
                }
            }
            room.is_stirred = false;
            let voices = room.voices.clone();
            let volume = room.volume;
            drop(room);
            if voices.iter().any(|voice| voice.lock().is_heard()) {
                rested = Duration::ZERO;
            } else {
                rested += PART_TIME;
                if device.is_none() {
                    rested = REST;
                    continue;
                }
            }
            frames.fill([0.0; 2]);
            let mut is_hungry = false;
            for voice in &voices {
                let mut state = voice.lock();
                state.mix(&mut frames);
                is_hungry |= state.is_hungry();
            }
            if is_hungry {
                self.lock().is_hungry = true;
                self.feeder.notify_one();
            }
            finish(&mut frames, &mut loud, volume);
            let delay = device.get_or_insert_with(Device::open).write(&frames);
            let now = Instant::now();
            for voice in &voices {
                voice.lock().sent(now, now + delay);
            }
        }
    }
}

/// Does what `voice` needs next, and gives whether it needed something.
fn step(voice: &Voice, feed: &mut Feed, waker: &Waker, frames: &mut Vec<Frame>) -> bool {
    let job = voice.lock().job();
    let done = match job {
        Job::Nothing => return false,
        Job::Seek(time) => feed.seek(time).map(|()| true),
        Job::Frames => {
            frames.clear();
            fill(voice, feed, waker, frames)
        }
    };
    done.unwrap_or_else(|error| {
        voice.lock().fail(error);
        true
    })
}

/// Adds the next part of `feed` to `voice`, which can be the first one again. Gives `false` when
/// it has not come yet.
fn fill(
    voice: &Voice,
    feed: &mut Feed,
    waker: &Waker,
    frames: &mut Vec<Frame>,
) -> Result<bool, Error> {
    let part = feed.next(waker, frames)?;
    let mut state = voice.lock();
    state.duration = feed.duration();
    match part {
        Part::More => state.add(frames),
        Part::Jump(time) => {
            state.mark(time);
            state.add(frames);
        }
        Part::Waiting => {
            state.starve();
            return Ok(false);
        }
        Part::Over if state.is_looping && state.has_frames() => {
            state.mark(Duration::ZERO);
            drop(state);
            feed.rewind()?;
        }
        Part::Over => {
            feed.finish(frames);
            state.add(frames);
            state.finish();
        }
    }
    Ok(true)
}

/// Brings all to the volume asked for, and within what a device plays.
fn finish(frames: &mut [Frame], loud: &mut f32, volume: f32) {
    let step = (volume - *loud) / frames.len() as f32;
    for frame in frames {
        *loud += step;
        *frame = frame.map(|x| (x * *loud).clamp(-1.0, 1.0));
    }
    *loud = volume;
}
