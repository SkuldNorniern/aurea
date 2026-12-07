//! Steady frame times from jittery frame timers.
//!
//! Pass each frame's time since a fixed origin to [`FrameClock::advance`], and use the steady time
//! and step it returns.
//!
//! ```
//! use aurea_runtime::FrameClock;
//! use std::time::Duration;
//!
//! let mut clock = FrameClock::new();
//! let (_, first) = clock.advance(Duration::ZERO);
//! assert_eq!(first, Duration::ZERO);
//! let (_, step) = clock.advance(Duration::from_millis(17));
//! assert!((step.as_secs_f64() - 0.017).abs() < 1e-6);
//! ```

use core::time::Duration;

/// A gap longer than this is idle time or a hang, not a frame rate.
const MAX_FRAME_GAP: f64 = 0.1;
/// How far a gap can be from the period, as a fraction of it, and still count as on time.
const ON_TIME: f64 = 0.25;
/// Late or early frames in a row that mean the rate changed.
const NEW_RATE: u32 = 3;

/// Turns frame timer readings into steady frame times, so motion doesn't wobble: frames reach the
/// screen on a steady beat, whenever their timer happened to fire.
///
/// It learns the frame period from the gaps between frames. A gap over 0.1 s counts as idle time
/// and is not smoothed.
#[derive(Debug, Default)]
pub struct FrameClock {
    /// The steady time of the last frame, and when it really ran.
    last: Option<(Duration, Duration)>,
    period: Option<f64>,
    off_beat: u32,
}

impl FrameClock {
    /// A clock that has seen no frames yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes a frame at `now`, the time since the origin. Returns the steady frame time and the
    /// step since the previous one. The first frame's step is zero.
    ///
    /// A frame far off the beat, or after a gap over 0.1 s, is not smoothed: it returns its real
    /// time and the beat starts again from there.
    pub fn advance(&mut self, now: Duration) -> (Duration, Duration) {
        let Some((time, real)) = self.last else {
            self.last = Some((now, now));
            return (now, Duration::ZERO);
        };
        let gap = now.saturating_sub(real).as_secs_f64();
        let elapsed = now.saturating_sub(time);
        if gap > MAX_FRAME_GAP {
            self.period = None;
            self.off_beat = 0;
            self.last = Some((now, now));
            return (now, elapsed);
        }
        let period = self.period.unwrap_or(gap);
        if (gap - period).abs() > period * ON_TIME {
            self.off_beat += 1;
            self.period = Some(if self.off_beat >= NEW_RATE {
                gap
            } else {
                period
            });
            self.last = Some((now, now));
            return (now, elapsed);
        }
        self.off_beat = 0;
        let period = period + (gap - period) / 16.0;
        self.period = Some(period);
        let behind = elapsed.as_secs_f64() - period;
        if behind.abs() > period / 2.0 {
            self.last = Some((now, now));
            return (now, elapsed);
        }
        let step = Duration::from_secs_f64(period + behind / 4.0);
        let steady = time.saturating_add(step);
        self.last = Some((steady, now));
        (steady, step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    /// Runs the clock over gaps in milliseconds; returns each step in milliseconds and how far the
    /// clock ended from real time.
    fn run_clock(gaps: &[f64]) -> (Vec<f64>, f64) {
        let mut clock = FrameClock::new();
        clock.advance(Duration::ZERO);
        let (mut real, mut time) = (Duration::ZERO, Duration::ZERO);
        let steps = gaps
            .iter()
            .map(|gap| {
                real += Duration::from_secs_f64(gap / 1000.0);
                let (at, step) = clock.advance(real);
                time = at;
                step.as_secs_f64() * 1000.0
            })
            .collect();
        let off = real.abs_diff(time);
        (steps, off.as_secs_f64() * 1000.0)
    }

    #[test]
    fn jitter_stays_out_of_frame_times() {
        let gaps: Vec<f64> = (0..600)
            .map(|i| 16.667 + if i % 2 == 0 { 1.5 } else { -1.5 })
            .collect();
        let (steps, off) = run_clock(&gaps);
        for step in &steps[120..] {
            assert!((step - 16.667).abs() < 0.5, "step {step}");
        }
        assert!(off < 3.0, "ended {off} ms from real time");
    }

    #[test]
    fn slow_jitter_never_drifts_from_real_time() {
        // A sawtooth in [-2, 2) ms, slow enough to look like drift.
        let gaps: Vec<f64> = (0..2000)
            .map(|i| 16.667 + (f64::from(i % 400) - 200.0) / 100.0 + 0.02)
            .collect();
        let (_, off) = run_clock(&gaps);
        assert!(
            off < 16.667 / 2.0,
            "ended {off} ms from real time, half a frame or more"
        );
    }

    #[test]
    fn a_dropped_frame_keeps_the_rate_and_a_new_rate_is_learned() {
        let mut gaps = vec![16.667; 120];
        gaps.push(33.3);
        gaps.extend([16.667; 60]);
        gaps.extend([6.944; 60]);
        let (steps, _) = run_clock(&gaps);
        assert!((steps[120] - 33.3).abs() < 0.5, "step {}", steps[120]);
        assert!((steps[121] - 16.667).abs() < 0.1, "after {}", steps[121]);
        let last = steps[steps.len() - 1];
        assert!((last - 6.944).abs() < 0.3, "settled on {last}");
    }

    #[test]
    fn idle_time_is_not_smoothed_away() {
        let mut gaps = vec![16.667; 30];
        gaps.push(5000.0);
        gaps.extend([16.667; 30]);
        let (steps, off) = run_clock(&gaps);
        assert!((steps[30] - 5000.0).abs() < 1.0);
        assert!((steps[60] - 16.667).abs() < 0.5);
        assert!(off < 1.0);
    }
}
