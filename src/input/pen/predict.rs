//! Pen prediction for hosts that send no predicted samples: the next few points of a stroke,
//! extrapolated from its last contact samples.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::window::{PenPhase, PenSample, WindowEvent};

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Turns synthesized `PenPredicted` events on or off for the whole app.
pub(super) fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Samples kept, newest last.
const KEPT: usize = 4;
/// Samples older than this, against the newest, do not count toward the velocity.
const WINDOW: Duration = Duration::from_millis(40);
/// The velocity needs at least this much time between its samples, or it is mostly noise.
const MIN_SPAN: Duration = Duration::from_millis(2);
/// No prediction when the newest sample is older than this at the time of the call.
const STALE: Duration = Duration::from_millis(50);
/// Logical pixels per second under which the pen counts as still.
const STILL: f64 = 20.0;
/// How far ahead each predicted point is, after the newest sample.
const STEPS: [Duration; 2] = [Duration::from_millis(8), Duration::from_millis(16)];
/// Time constant of the velocity's decay: the pen is not assumed to hold its speed.
const DECAY: f64 = 0.04;

/// The recent contact samples of one stroke.
#[derive(Debug, Default)]
pub(crate) struct Predictor {
    samples: [PenSample; KEPT],
    len: usize,
}

#[cfg_attr(not(feature = "pen"), allow(dead_code))]
impl Predictor {
    fn clear(&mut self) {
        self.len = 0;
    }

    fn push(&mut self, sample: PenSample) {
        if self.len == KEPT {
            self.samples.copy_within(1.., 0);
            self.len -= 1;
        }
        self.samples[self.len] = sample;
        self.len += 1;
    }

    /// Takes one reading: contact grows the stroke, a press starts it over, anything else ends it.
    fn feed(&mut self, sample: &PenSample) {
        match sample.phase {
            PenPhase::Down => {
                self.clear();
                self.push(*sample);
            }
            PenPhase::Move if self.len > 0 => self.push(*sample),
            _ => self.clear(),
        }
    }

    /// Where the pen is heading, as up to two points ahead of the newest sample, or none while the
    /// stroke is short, still or stale. `now` is on the samples' clock.
    fn ahead(&self, now: Duration) -> Option<[PenSample; 2]> {
        let samples = &self.samples[..self.len];
        let last = *samples.last()?;
        if now.saturating_sub(last.time) > STALE {
            return None;
        }
        let first = samples
            .iter()
            .find(|s| last.time.saturating_sub(s.time) <= WINDOW)?;
        let span = last.time.saturating_sub(first.time);
        if span < MIN_SPAN {
            return None;
        }
        let secs = span.as_secs_f64();
        let (vx, vy) = ((last.x - first.x) / secs, (last.y - first.y) / secs);
        if vx.hypot(vy) < STILL {
            return None;
        }
        Some(STEPS.map(|step| {
            let h = step.as_secs_f64();
            // distance travelled while the speed decays exponentially
            let reach = DECAY * (1.0 - (-h / DECAY).exp());
            PenSample {
                x: last.x + vx * reach,
                y: last.y + vy * reach,
                phase: PenPhase::Move,
                time: last.time + step,
                ..last
            }
        }))
    }

    /// Reads the pen samples in `events` and, when the last of them leaves the tip down, appends
    /// the prediction for it as `PenPredicted` events.
    pub(crate) fn extend(&mut self, events: &mut Vec<WindowEvent>, now: Duration) {
        let mut touched = false;
        for sample in events.iter().flat_map(WindowEvent::pen_samples) {
            self.feed(sample);
            touched = true;
        }
        if !touched || !enabled() {
            if !enabled() {
                self.clear();
            }
            return;
        }
        if let Some(points) = self.ahead(now) {
            events.extend(points.map(WindowEvent::PenPredicted));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64, ms: u64, phase: PenPhase) -> WindowEvent {
        WindowEvent::Pen(PenSample {
            x,
            y,
            pressure: 0.5,
            phase,
            time: Duration::from_millis(ms),
            ..PenSample::default()
        })
    }

    fn line(phase_last: PenPhase, speed: f64) -> Vec<WindowEvent> {
        let mut events = vec![at(0.0, 0.0, 100, PenPhase::Down)];
        for i in 1..5u64 {
            let phase = if i == 4 { phase_last } else { PenPhase::Move };
            events.push(at(speed * 0.004 * i as f64, 0.0, 100 + 4 * i, phase));
        }
        events
    }

    fn predicted(events: &[WindowEvent]) -> Vec<PenSample> {
        events
            .iter()
            .filter_map(|e| match e {
                WindowEvent::PenPredicted(s) => Some(*s),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_straight_line_goes_on_ahead_of_the_pen() {
        let mut events = line(PenPhase::Move, 1000.0);
        Predictor::default().extend(&mut events, Duration::from_millis(117));
        let ahead = predicted(&events);
        assert_eq!(ahead.len(), 2);
        assert!(ahead[0].x > 16.0 && ahead[1].x > ahead[0].x);
        assert!(ahead[1].x < 16.0 + 1000.0 * 0.016, "decay only shortens");
        assert!(ahead.iter().all(|s| s.y == 0.0 && s.pressure == 0.5));
        assert!(ahead.iter().all(|s| s.phase == PenPhase::Move));
        assert!(ahead[0].time > Duration::from_millis(116));
    }

    #[test]
    fn nothing_for_hover_the_end_of_a_stroke_or_a_still_pen() {
        let now = Duration::from_millis(117);
        for events in [line(PenPhase::Up, 1000.0), line(PenPhase::Cancel, 1000.0)] {
            let mut events = events;
            Predictor::default().extend(&mut events, now);
            assert!(predicted(&events).is_empty());
        }
        let mut hover: Vec<_> = (0..5u64)
            .map(|i| at(i as f64 * 4.0, 0.0, 100 + 4 * i, PenPhase::Hover))
            .collect();
        Predictor::default().extend(&mut hover, now);
        assert!(predicted(&hover).is_empty());
        let mut still = line(PenPhase::Move, 0.0);
        Predictor::default().extend(&mut still, now);
        assert!(predicted(&still).is_empty());
        let mut old = line(PenPhase::Move, 1000.0);
        Predictor::default().extend(&mut old, Duration::from_millis(400));
        assert!(predicted(&old).is_empty(), "stale");
    }

    #[test]
    fn a_new_press_forgets_the_old_stroke() {
        let mut predictor = Predictor::default();
        let mut first = line(PenPhase::Move, 1000.0);
        predictor.extend(&mut first, Duration::from_millis(117));
        let mut next = vec![at(500.0, 0.0, 120, PenPhase::Down)];
        predictor.extend(&mut next, Duration::from_millis(121));
        assert!(predicted(&next).is_empty(), "one sample has no direction");
    }
}
