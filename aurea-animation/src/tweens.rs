//! Values that ease towards targets, one per key, for UI state such as hover highlights, selections
//! and panels sliding in.

use std::collections::HashMap;
use std::hash::Hash;
use std::mem::take;
use std::time::Instant;

use aurea_foundation::FastBuild;

const SNAP: f32 = 0.002;
/// Longest step while moving: past this a stall shows as a jump rather than slow motion.
const MAX_STEP: f32 = 1.0 / 10.0;
/// First step after nothing moved, when the time since the last frame says nothing.
const FIRST_STEP: f32 = 1.0 / 60.0;

#[derive(Debug)]
struct Value {
    now: f32,
    used: bool,
}

/// Eased values, one per key, for UI state.
///
/// Call [`Tweens::frame`] once per frame, read the values with [`Tweens::to`] and the like, and
/// draw again while [`Tweens::busy`] is true.
///
/// ```
/// use aurea_animation::Tweens;
///
/// let mut tweens = Tweens::new();
/// tweens.frame();
/// // The first frame has no time to move in, so the value starts at `start`.
/// assert_eq!(tweens.from_to("panel", 0.0, 1.0, 8.0), 0.0);
/// assert!(tweens.busy());
/// ```
#[derive(Debug)]
pub struct Tweens<K> {
    values: HashMap<K, Value, FastBuild>,
    start: Instant,
    last: Option<Instant>,
    dt: f32,
    busy: bool,
    instant: bool,
}

impl<K> Default for Tweens<K> {
    fn default() -> Self {
        Self {
            values: HashMap::default(),
            start: Instant::now(),
            last: None,
            dt: 0.0,
            busy: false,
            instant: false,
        }
    }
}

impl<K: Eq + Hash + Copy> Tweens<K> {
    /// Creates an empty set of tweens.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes values jump straight to their targets, for reduced motion. Off by default.
    ///
    /// ```
    /// use aurea_animation::Tweens;
    ///
    /// let mut tweens = Tweens::<u32>::new();
    /// tweens.set_instant(true);
    /// tweens.frame();
    /// assert_eq!(tweens.from_to(1, 0.0, 1.0, 8.0), 1.0);
    /// assert!(!tweens.busy());
    /// ```
    pub fn set_instant(&mut self, instant: bool) {
        self.instant = instant;
    }

    /// Starts a frame. Measures the time since the last one, and forgets values that the last frame
    /// did not read.
    ///
    /// The step is capped at 0.1 s while values were moving, and at 1/60 s after a quiet frame.
    pub fn frame(&mut self) {
        self.frame_at(Instant::now());
    }

    /// Like [`Tweens::frame`], with the time given. The first call sets what [`Tweens::time_at`]
    /// counts from.
    pub fn frame_at(&mut self, now: Instant) {
        if self.last.is_none() {
            self.start = now;
        }
        let limit = if self.busy { MAX_STEP } else { FIRST_STEP };
        self.dt = self
            .last
            .map_or(0.0, |l| now.duration_since(l).as_secs_f32().min(limit));
        self.last = Some(now);
        self.values.retain(|_, v| take(&mut v.used));
        self.busy = false;
    }

    /// Whether values jump straight to their targets, as [`Tweens::set_instant`] set.
    pub fn is_instant(&self) -> bool {
        self.instant
    }

    /// Seconds since the first frame, or since made before one. For looping effects.
    pub fn time(&self) -> f32 {
        self.time_at(Instant::now())
    }

    /// Like [`Tweens::time`] at `now`: seconds since these tweens were made, or since the first
    /// [`Tweens::frame_at`] if that came later.
    pub fn time_at(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.start).as_secs_f32()
    }

    /// Whether something moved this frame and wants another frame.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Asks for another frame, for effects driven by [`Tweens::time`] rather than a value. Does
    /// nothing in instant mode.
    ///
    /// ```
    /// use aurea_animation::Tweens;
    ///
    /// let mut tweens = Tweens::<u32>::new();
    /// tweens.frame();
    /// assert!(!tweens.busy());
    /// tweens.keep_busy();
    /// assert!(tweens.busy());
    /// ```
    pub fn keep_busy(&mut self) {
        if !self.instant {
            self.busy = true;
        }
    }

    /// Moves `key` towards `target` and returns its new value. Each second closes all but
    /// `e^-rate` of the gap. A key seen for the first time starts at `target`.
    ///
    /// A non-finite `target` leaves the value where it is and asks for no frame.
    ///
    /// ```
    /// use aurea_animation::Tweens;
    ///
    /// let mut tweens = Tweens::new();
    /// tweens.frame();
    /// // A new key starts at its target, so the first call has nothing to ease from.
    /// assert_eq!(tweens.to("alpha", 0.75, 10.0), 0.75);
    /// assert_eq!(tweens.get("alpha"), Some(0.75));
    /// ```
    pub fn to(&mut self, key: K, target: f32, rate: f32) -> f32 {
        self.towards(key, target, rate, rate)
    }

    /// Like [`Tweens::to`], with `up` used while the value rises and `down` while it falls.
    pub fn towards(&mut self, key: K, target: f32, up: f32, down: f32) -> f32 {
        let dt = self.dt;
        let instant = self.instant;
        let v = self.values.entry(key).or_insert(Value {
            now: finite_or_zero(target),
            used: true,
        });
        v.used = true;
        // A non-finite target: keep the value and ask for no frame.
        if !target.is_finite() {
            return v.now;
        }
        if instant || v.now == target {
            v.now = target;
            return target;
        }
        let rate = if target > v.now { up } else { down };
        if !rate.is_finite() {
            v.now = target;
            return target;
        }
        v.now += (target - v.now) * (1.0 - (-rate * dt).exp());
        if (target - v.now).abs() < SNAP * target.abs().max(1.0) {
            v.now = target;
        } else {
            self.busy = true;
        }
        v.now
    }

    /// Like [`Tweens::to`], but a key seen for the first time starts at `start` and eases from
    /// there.
    pub fn from_to(&mut self, key: K, start: f32, target: f32, rate: f32) -> f32 {
        self.values.entry(key).or_insert(Value {
            now: finite_or_zero(start),
            used: true,
        });
        self.to(key, target, rate)
    }

    /// The current value of `key`, or `None` if there is none. Unlike [`Tweens::to`], this does not
    /// keep the value for the next frame.
    ///
    /// ```
    /// use aurea_animation::Tweens;
    ///
    /// let mut tweens = Tweens::<&str>::new();
    /// assert_eq!(tweens.get("panel"), None);
    /// tweens.set("panel", 0.5);
    /// assert_eq!(tweens.get("panel"), Some(0.5));
    /// ```
    pub fn get(&self, key: K) -> Option<f32> {
        self.values.get(&key).map(|v| v.now)
    }

    /// Sets `key` to `value` at once, with no easing, and keeps it for the next frame. A value that
    /// is not finite is stored as 0. Asks for a frame if the value changed.
    ///
    /// ```
    /// use aurea_animation::Tweens;
    ///
    /// let mut tweens = Tweens::<u32>::new();
    /// tweens.set(1, 0.5);
    /// assert!(tweens.busy());
    /// assert_eq!(tweens.get(1), Some(0.5));
    /// ```
    pub fn set(&mut self, key: K, value: f32) {
        let value = finite_or_zero(value);
        let moved = self.values.get(&key).is_none_or(|v| v.now != value);
        self.values.insert(
            key,
            Value {
                now: value,
                used: true,
            },
        );
        if moved && !self.instant {
            self.busy = true;
        }
    }
}

/// A value that can be eased from: anything that is not a finite number starts at zero.
fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn values_ease_to_their_target_and_settle() {
        let mut t = Tweens::new();
        t.frame();
        assert_eq!(t.to("bar", 0.0, 14.0), 0.0);
        t.dt = 0.016;
        let first = t.to("bar", 2.0, 14.0);
        assert!(first > 0.0 && first < 2.0);
        assert!(t.busy());
        for _ in 0..200 {
            t.busy = false;
            t.to("bar", 2.0, 14.0);
        }
        assert_eq!(t.to("bar", 2.0, 14.0), 2.0);
        assert!(!t.busy());
    }

    #[test]
    fn a_slow_frame_keeps_its_time_only_while_moving() {
        let mut t = Tweens::new();
        t.frame();
        t.to("x", 0.0, 10.0);
        t.last = Instant::now().checked_sub(Duration::from_millis(50));
        t.frame();
        assert!(t.dt <= FIRST_STEP, "after idling {}", t.dt);
        t.dt = 0.016;
        t.to("x", 1.0, 10.0);
        assert!(t.busy());
        t.last = Instant::now().checked_sub(Duration::from_millis(50));
        t.frame();
        assert!(t.dt >= 0.05 && t.dt <= MAX_STEP, "while moving {}", t.dt);
    }

    #[test]
    fn unread_values_are_forgotten() {
        let mut t = Tweens::new();
        t.frame();
        t.set("page", 0.0);
        t.frame();
        t.frame();
        assert_eq!(t.to("page", 1.0, 11.0), 1.0);
    }

    #[test]
    fn instant_mode_never_animates() {
        let mut t = Tweens::new();
        t.set_instant(true);
        t.frame();
        t.to("x", 0.0, 10.0);
        t.dt = 0.016;
        assert_eq!(t.to("x", 1.0, 10.0), 1.0);
        t.keep_busy();
        assert!(!t.busy());
    }

    #[test]
    fn from_to_eases_in_from_its_start() {
        let mut t = Tweens::new();
        t.frame();
        t.dt = 0.016;
        let first = t.from_to("guide", 0.0, 1.0, 3.5);
        assert!(first > 0.0 && first < 1.0);
        assert!(t.busy());
        assert!(t.from_to("guide", 0.0, 1.0, 3.5) > first);
    }

    #[test]
    fn from_to_starts_again_after_it_is_forgotten() {
        let mut t = Tweens::new();
        t.frame();
        t.dt = 0.016;
        assert!(t.from_to("card", 0.0, 1.0, 3.5) > 0.0);
        t.frame();
        t.frame();
        t.dt = 0.0;
        assert_eq!(t.from_to("card", 0.0, 1.0, 3.5), 0.0);
    }

    #[test]
    fn get_peeks_without_keeping_the_value() {
        let mut t = Tweens::new();
        assert_eq!(t.get("x"), None);
        t.frame();
        t.to("x", 2.0, 10.0);
        assert_eq!(t.get("x"), Some(2.0));
        t.frame();
        assert_eq!(t.get("x"), Some(2.0));
        t.frame();
        assert_eq!(t.get("x"), None);
    }

    #[test]
    fn a_nan_target_or_rate_does_not_stick() {
        let mut t = Tweens::new();
        t.frame();
        t.to("target", 0.3, 10.0);
        t.dt = 0.016;
        let v = t.to("target", f32::NAN, 10.0);
        assert!(v.is_finite());
        assert!(!t.busy(), "a NaN target asks for no frame");

        t.to("rate", 0.0, 10.0);
        assert_eq!(t.to("rate", 1.0, f32::NAN), 1.0);

        t.set("stored", f32::NAN);
        assert!(t.to("stored", 1.0, 10.0).is_finite());
    }

    #[test]
    fn parking_the_same_value_again_goes_idle() {
        let mut t = Tweens::new();
        t.frame();
        t.set("park", 0.5);
        assert!(t.busy(), "a new value moves");
        t.frame();
        t.set("park", 0.5);
        assert!(!t.busy(), "the same value parked again is not a move");
        t.frame();
        t.set("park", 0.6);
        assert!(t.busy(), "a different value moves");
    }
}
