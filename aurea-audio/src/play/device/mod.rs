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

/// How soon a speaker is looked for when there is none.
const RETRY: Duration = Duration::from_secs(3);

/// How long that takes at most after speakers that did not play.
const MAX_RETRY: Duration = Duration::from_secs(48);

/// The device went away, or never was there.
struct Lost;

pub(super) struct Device {
    output: Output,
    /// The frames the speaker took since it was opened.
    taken: usize,
    /// When the next speaker is looked for, after there was none.
    retry: Duration,
}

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
        let mut device = Self {
            output: Output::Silent(Clock::new()),
            taken: 0,
            retry: RETRY,
        };
        device.look();
        device
    }

    /// Changes to the speaker there is now, if any.
    fn look(&mut self) {
        self.taken = 0;
        self.output = match system::Speaker::open() {
            Ok(speaker) => Output::System(speaker),
            Err(Lost) => Output::Silent(Clock::new()),
        };
    }

    /// Goes on after the speaker was lost.
    fn recover(&mut self) {
        // one that is full and plays nothing would hold everything up again
        let is_dead = self.taken as f64 / f64::from(RATE) <= HELD.as_secs_f64() * 2.0;
        if is_dead {
            self.output = Output::Silent(Clock::new());
            self.retry = (self.retry * 2).min(MAX_RETRY);
        } else {
            self.retry = RETRY;
            self.look();
        }
    }

    /// Plays `frames`, and gives how long until the last of them is heard.
    pub(super) fn write(&mut self, frames: &[Frame]) -> Duration {
        if let Output::Silent(clock) = &self.output
            && clock.since.elapsed() >= self.retry
        {
            self.look();
        }
        if let Output::System(speaker) = &mut self.output {
            if let Ok(delay) = speaker.write(frames) {
                self.taken = self.taken.saturating_add(frames.len());
                return delay;
            }
            self.recover();
        }
        match &mut self.output {
            // these are lost, and the next ones are heard
            Output::System(_) => Duration::ZERO,
            Output::Silent(clock) => clock.write(frames.len()),
        }
    }
}
