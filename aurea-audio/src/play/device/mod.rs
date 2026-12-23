//! What sound is heard on. Each system has one that takes frames at 48 kHz, and blocks until there
//! is room for them.

#[cfg(any(target_os = "linux", target_os = "android"))]
mod library;
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_vendor = "apple", path = "apple.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(
    not(any(
        target_os = "windows",
        target_vendor = "apple",
        target_os = "linux",
        target_os = "android"
    )),
    path = "none.rs"
)]
mod system;

use std::thread;
use std::time::{Duration, Instant};

use super::{Frame, RATE};

/// How much sound a device holds. Less could run out on a busy machine.
const HELD: Duration = Duration::from_millis(40);

/// How often a speaker is looked for when there is none.
const RETRY: Duration = Duration::from_secs(3);

/// The device went away, or never was there.
struct Lost;

pub(super) struct Device(Output);

enum Output {
    System(system::Speaker),
    /// Nothing is heard, in time.
    Silent(Clock),
}

/// Takes frames as fast as a device would.
struct Clock {
    /// When a speaker was looked for.
    since: Instant,
    /// When the frames so far are over.
    end: Instant,
}

impl Clock {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            since: now,
            end: now,
        }
    }

    fn write(&mut self, count: usize) -> Duration {
        self.end += Duration::from_secs_f64(count as f64 / f64::from(RATE));
        let left = self.end.saturating_duration_since(Instant::now());
        thread::sleep(left.saturating_sub(HELD));
        left.min(HELD)
    }
}

impl Device {
    pub(super) fn open() -> Self {
        Self(match system::Speaker::open() {
            Ok(speaker) => Output::System(speaker),
            Err(Lost) => Output::Silent(Clock::new()),
        })
    }

    /// Plays `frames`, and gives how long until the last of them is heard.
    pub(super) fn write(&mut self, frames: &[Frame]) -> Duration {
        if let Output::Silent(clock) = &mut self.0
            && clock.since.elapsed() >= RETRY
        {
            clock.since = Instant::now();
            if let Ok(speaker) = system::Speaker::open() {
                self.0 = Output::System(speaker);
            }
        }
        if let Output::System(speaker) = &mut self.0 {
            if let Ok(delay) = speaker.write(frames) {
                return delay;
            }
            // another one may be there already
            *self = Self::open();
        }
        match &mut self.0 {
            // these are lost, and the next ones are heard
            Output::System(_) => Duration::ZERO,
            Output::Silent(clock) => clock.write(frames.len()),
        }
    }
}
