//! A finger's scrolling speed, and the scroll it throws when it lifts: one feel for every list.

use std::time::{Duration, Instant};

/// A finger still for this long before it lifts throws nothing.
const REST: Duration = Duration::from_millis(100);
/// Slower than this, in pixels a second, a throw doesn't start and a fling stops.
const STOP: f32 = 30.0;

/// How fast a finger moves a scroll offset, smoothed over its last moves.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Throw {
    speed: f32,
    at: Instant,
}

impl Throw {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            speed: 0.0,
            at: now,
        }
    }

    /// The offset moved `by` at `now`. The newest move counts most, so the throw is the one the
    /// finger left with.
    pub(crate) fn moved(&mut self, by: f32, now: Instant) {
        let dt = now.duration_since(self.at).as_secs_f32();
        if by != 0.0 && dt > 0.0 {
            self.speed = by / dt * 0.7 + self.speed * 0.3;
            self.at = now;
        }
    }

    /// The fling a lift at `now` leaves: none when the finger rested first, moved slowly, or
    /// motion is `reduced`.
    pub(crate) fn release(self, now: Instant, reduced: bool) -> Option<Fling> {
        let moving = now.duration_since(self.at) < REST && self.speed.abs() >= STOP;
        (moving && !reduced).then_some(Fling {
            speed: self.speed,
            at: now,
        })
    }
}

/// A scroll still moving after the finger lifted.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fling {
    speed: f32,
    at: Instant,
}

impl Fling {
    #[cfg(test)]
    pub(crate) fn new(speed: f32, at: Instant) -> Self {
        Self { speed, at }
    }

    #[cfg(test)]
    pub(crate) fn speed(self) -> f32 {
        self.speed
    }

    /// Moves on to `now`, losing `decay` of its speed a second: how far the offset goes, and
    /// whether it still moves after. The distance is the decay's own, so frame rate doesn't
    /// change the path.
    pub(crate) fn step(&mut self, now: Instant, decay: f32) -> (f32, bool) {
        let dt = now.duration_since(self.at).as_secs_f32();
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
            let mut fling = Fling {
                speed: 1000.0,
                at: start,
            };
            (1..=frames)
                .map(|i| {
                    fling
                        .step(start + Duration::from_secs(1) * i / frames, 2.0)
                        .0
                })
                .sum::<f32>()
        };
        assert!(
            (run(10) - run(120)).abs() < 0.01,
            "{} {}",
            run(10),
            run(120)
        );
    }
}
