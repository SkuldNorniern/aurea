//! A finger's scrolling speed, and the scroll it throws when it lifts: one feel for every list.
//!
//! An app that keeps its own scroll offset can use the same feel:
//!
//! ```rust
//! use aurea::ui::Throw;
//! use std::time::Instant;
//!
//! let now = Instant::now();
//! let mut offset = 0.0_f32;
//! let mut throw = Throw::new(now);
//! // while the finger moves, move the offset and tell the throw
//! offset += 40.0;
//! throw.moved(40.0, now);
//! // when it lifts
//! let mut fling = throw.release(now, false);
//! // every frame after that
//! if let Some(mut f) = fling.take() {
//!     let (travel, going) = f.step(Instant::now());
//!     offset += travel;
//!     if going {
//!         fling = Some(f);
//!     }
//! }
//! # let _ = (offset, fling);
//! ```

use std::time::{Duration, Instant};

/// A finger still for this long before it lifts throws nothing.
const REST: Duration = Duration::from_millis(100);
/// Slower than this, in pixels a second, a throw doesn't start and a fling stops.
const STOP: f32 = 30.0;

/// How much of a flung list's speed goes each second: a long glide, as on iOS.
pub const FLING_DECAY: f32 = 2.0;

/// How fast a finger moves a scroll offset, smoothed over its last moves.
#[derive(Clone, Copy, Debug)]
pub struct Throw {
    speed: f32,
    at: Instant,
}

impl Throw {
    /// A throw that has not moved yet, as of `now`.
    pub fn new(now: Instant) -> Self {
        Self {
            speed: 0.0,
            at: now,
        }
    }

    /// The offset moved `by` at `now`. The newest move counts most, so the throw is the one the
    /// finger left with.
    pub fn moved(&mut self, by: f32, now: Instant) {
        let dt = now.duration_since(self.at).as_secs_f32();
        if by != 0.0 && dt > 0.0 {
            self.speed = by / dt * 0.7 + self.speed * 0.3;
            self.at = now;
        }
    }

    /// The fling a lift at `now` leaves: none when the finger rested first, moved slowly, or
    /// motion is `reduced`.
    pub fn release(self, now: Instant, reduced: bool) -> Option<Fling> {
        let moving = now.duration_since(self.at) < REST && self.speed.abs() >= STOP;
        (moving && !reduced).then_some(Fling {
            speed: self.speed,
            at: now,
            decay: FLING_DECAY,
        })
    }
}

/// A scroll still moving after the finger lifted.
#[derive(Clone, Copy, Debug)]
pub struct Fling {
    speed: f32,
    at: Instant,
    decay: f32,
}

impl Fling {
    #[cfg(test)]
    pub(crate) fn new(speed: f32, at: Instant) -> Self {
        Self {
            speed,
            at,
            decay: FLING_DECAY,
        }
    }

    #[cfg(test)]
    pub(crate) fn speed(self) -> f32 {
        self.speed
    }

    /// The same fling losing `decay` of its speed a second instead of [`FLING_DECAY`]. Zero never
    /// slows. NaN, infinity and less than zero are ignored.
    #[must_use]
    pub fn decay(mut self, decay: f32) -> Self {
        if decay.is_finite() && decay >= 0.0 {
            self.decay = decay;
        }
        self
    }

    /// Old name of [`decay`](Self::decay).
    #[deprecated(since = "0.2.0", note = "use `decay`")]
    #[must_use]
    pub fn with_decay(self, decay: f32) -> Self {
        self.decay(decay)
    }

    /// Moves on to `now`: how far the offset goes, and whether it still moves after. The
    /// distance is the decay's own, so frame rate doesn't change the path.
    pub fn step(&mut self, now: Instant) -> (f32, bool) {
        let dt = now.duration_since(self.at).as_secs_f32();
        let decay = self.decay;
        let keep = (-decay * dt).exp();
        let travel = if decay > 0.0 {
            self.speed * (1.0 - keep) / decay
        } else {
            self.speed * dt
        };
        self.speed *= keep;
        self.at = now;
        (travel, self.speed.abs() >= STOP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fling_goes_as_far_whatever_the_frame_rate() {
        let start = Instant::now();
        let run = |frames: u32| {
            let mut fling = Fling::new(1000.0, start).decay(2.0);
            (1..=frames)
                .map(|i| fling.step(start + Duration::from_secs(1) * i / frames).0)
                .sum::<f32>()
        };
        assert!(
            (run(10) - run(120)).abs() < 0.01,
            "{} {}",
            run(10),
            run(120)
        );
    }

    #[test]
    fn a_flick_flings_and_a_rest_or_reduced_motion_does_not() {
        let start = Instant::now();
        let flick = |rest: u64, reduced: bool| {
            let mut throw = Throw::new(start);
            throw.moved(20.0, start + Duration::from_millis(10));
            throw.release(start + Duration::from_millis(10 + rest), reduced)
        };
        assert!(flick(0, false).is_some());
        assert!(flick(200, false).is_none());
        assert!(flick(0, true).is_none());
    }
}
