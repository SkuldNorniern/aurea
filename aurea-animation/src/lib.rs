//! Time-based animations and eased values, with no dependency on a window: `Animation` for a timed
//! run, `Tweens` for values that ease towards targets. `aurea::animation` is this crate.
//!
//! Without `std`: `Animation`, `EaseMode` and `smoothstep`. `Tweens` needs `std` for its clock and
//! map.

#![cfg_attr(not(feature = "std"), no_std)]

/// Easing functions.
pub mod easing;
#[cfg(feature = "std")]
pub mod tweens;
pub use easing::{EaseMode, smoothstep};
#[cfg(feature = "std")]
pub use tweens::Tweens;

use core::time::Duration;

/// A timed run from 0 to 1, shaped by an easing curve.
///
/// Pass the time since the last frame to [`Animation::tick`].
///
/// ```rust
/// use std::time::Duration;
/// use aurea_animation::{Animation, EaseMode};
///
/// let mut anim = Animation::new(Duration::from_secs(2)).ease(EaseMode::InQuad);
/// assert_eq!(anim.tick(Duration::from_secs(1)), Some(0.25));
/// assert_eq!(anim.tick(Duration::from_secs(1)), Some(1.0));
/// assert_eq!(anim.tick(Duration::from_secs(1)), None);
/// ```
pub struct Animation {
    duration: Duration,
    easing: EaseMode,
    elapsed: Duration,
    looping: bool,
}

/// One nanosecond short of the longest `Duration`, so `duration + 1ns` cannot overflow.
const LONGEST: Duration = Duration::new(u64::MAX, 999_999_998);

impl Animation {
    /// Creates an animation of `duration`, linear easing. A zero duration ends on the first tick.
    pub fn new(duration: Duration) -> Self {
        Self {
            duration: duration.min(LONGEST),
            easing: EaseMode::Linear,
            elapsed: Duration::ZERO,
            looping: false,
        }
    }

    /// Sets the easing curve applied to the progress.
    pub fn ease(mut self, mode: EaseMode) -> Self {
        self.easing = mode;
        self
    }

    /// Sets whether the animation repeats. A looping animation never ends, so [`Animation::tick`]
    /// always returns `Some`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use aurea_animation::Animation;
    ///
    /// let mut spin = Animation::new(Duration::from_secs(1)).looping(true);
    /// assert_eq!(spin.tick(Duration::from_millis(1500)), Some(0.5));
    /// assert!(!spin.is_done());
    /// ```
    pub fn looping(mut self, looping: bool) -> Self {
        self.looping = looping;
        self
    }

    /// Advances by `delta`, the time since the last tick, and returns the eased value.
    ///
    /// Returns `Some` while running. The frame that ends the run returns `Some(1.0)`, and later
    /// calls return `None`.
    pub fn tick(&mut self, delta: Duration) -> Option<f32> {
        if self.duration.is_zero() {
            if self.looping {
                return Some(self.easing.eval(1.0));
            }
            if self.elapsed > self.duration {
                return None;
            }
            self.elapsed = Duration::from_nanos(1);
            return Some(self.easing.eval(1.0));
        }

        if self.elapsed > self.duration {
            return None;
        }

        self.elapsed = self.elapsed.saturating_add(delta);

        if self.elapsed >= self.duration {
            if self.looping {
                const NANOS_PER_SEC: u128 = 1_000_000_000;
                let rem = self.elapsed.as_nanos() % self.duration.as_nanos();
                let secs = u64::try_from(rem / NANOS_PER_SEC).unwrap_or(0);
                let nanos = u32::try_from(rem % NANOS_PER_SEC).unwrap_or(0);
                self.elapsed = Duration::new(secs, nanos);
            } else {
                self.elapsed = self.duration.saturating_add(Duration::from_nanos(1));
                return Some(self.easing.eval(1.0));
            }
        }

        let t = (self.elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        Some(self.easing.eval(t))
    }

    /// Fraction of the time elapsed, clamped to [0, 1]. Ignores easing. A zero duration reads 1.
    ///
    /// ```
    /// use std::time::Duration;
    /// use aurea_animation::{Animation, EaseMode};
    ///
    /// let mut anim = Animation::new(Duration::from_secs(4)).ease(EaseMode::InQuad);
    /// anim.tick(Duration::from_secs(1));
    /// assert_eq!(anim.progress(), 0.25);
    /// ```
    pub fn progress(&self) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        (self.elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// Whether the run has ended. Never true for a looping animation.
    pub fn is_done(&self) -> bool {
        self.elapsed > self.duration
    }

    /// Restarts from the beginning. The duration, easing and looping are kept.
    ///
    /// ```
    /// use std::time::Duration;
    /// use aurea_animation::Animation;
    ///
    /// let mut anim = Animation::new(Duration::from_millis(100));
    /// anim.tick(Duration::from_millis(200));
    /// assert!(anim.is_done());
    /// anim.reset();
    /// assert!(!anim.is_done());
    /// assert_eq!(anim.progress(), 0.0);
    /// ```
    pub fn reset(&mut self) {
        self.elapsed = Duration::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_duration_looping_yields_the_end_value() {
        let mut anim = Animation::new(Duration::ZERO).looping(true);
        for _ in 0..3 {
            assert_eq!(anim.tick(Duration::from_millis(16)), Some(1.0));
        }
        assert_eq!(anim.progress(), 1.0);
    }

    #[test]
    fn zero_duration_finishes_after_one_tick() {
        let mut anim = Animation::new(Duration::ZERO);
        assert_eq!(anim.tick(Duration::from_millis(16)), Some(1.0));
        assert_eq!(anim.tick(Duration::from_millis(16)), None);
        assert!(anim.is_done());
    }

    #[test]
    fn zero_duration_progress_is_not_nan() {
        let anim = Animation::new(Duration::ZERO);
        assert!(anim.progress().is_finite());
        assert_eq!(anim.progress(), 1.0);
    }

    #[test]
    fn tick_yields_terminal_value_once() {
        let mut anim = Animation::new(Duration::from_millis(100));
        let last = anim.tick(Duration::from_millis(200));
        assert_eq!(last, Some(1.0), "must yield Some(1.0) on final frame");
        assert_eq!(
            anim.tick(Duration::from_millis(1)),
            None,
            "must return None after done"
        );
    }

    #[test]
    fn tick_looping_wraps() {
        let mut anim = Animation::new(Duration::from_millis(100)).looping(true);
        let first = anim.tick(Duration::from_millis(50));
        assert!(first.is_some());
        let wrapped = anim.tick(Duration::from_millis(80));
        assert!(
            wrapped.is_some(),
            "looping animation must never return None"
        );
        assert!(anim.progress() < 0.5);
    }

    #[test]
    fn progress_clamps_to_one() {
        let mut anim = Animation::new(Duration::from_millis(100));
        anim.tick(Duration::from_millis(200));
        assert_eq!(anim.progress(), 1.0);
    }

    #[test]
    fn a_long_frame_past_the_end_does_not_overflow() {
        let mut anim = Animation::new(Duration::from_secs(10));
        anim.tick(Duration::from_secs(5));
        assert_eq!(anim.tick(Duration::MAX), Some(1.0));
        assert!(anim.is_done());
    }

    #[test]
    fn the_longest_duration_finishes_without_overflow() {
        let mut anim = Animation::new(Duration::MAX);
        assert_eq!(anim.tick(Duration::MAX), Some(1.0));
        assert!(anim.is_done());
        assert_eq!(anim.tick(Duration::MAX), None);
    }

    #[test]
    fn reset_restarts() {
        let mut anim = Animation::new(Duration::from_millis(100));
        anim.tick(Duration::from_millis(200));
        assert!(anim.is_done());
        anim.reset();
        assert!(!anim.is_done());
        assert!(anim.tick(Duration::from_millis(50)).is_some());
    }
}
