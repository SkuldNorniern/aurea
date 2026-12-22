//! Scroll deltas, the device that scrolled, and where it falls in a gesture.

use super::key::Modifiers;

/// A scroll: how far, by what, and where in the gesture.
///
/// `delta_x` and `delta_y` are logical pixels on every system, right and up positive: what the
/// content under the pointer moves past, the way a scroll bar would go. Natural scrolling is
/// already in them. A wheel also gives its detents in `clicks`, so a control can step once a
/// detent without guessing how many pixels one is.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ScrollEvent {
    /// Pixels to the right, negative for left.
    pub delta_x: f64,
    /// Pixels up, negative for down.
    pub delta_y: f64,
    /// Wheel detents along x and y, signed like the deltas and fractional for fine wheels.
    /// `None` when the device has no detents: trackpads and fingers.
    pub clicks: Option<(f64, f64)>,
    /// What scrolled.
    pub source: ScrollSource,
    /// Where in a gesture this falls; a wheel has none.
    pub phase: ScrollPhase,
    /// The system's natural scrolling is on: content follows the fingers. Deltas already have it;
    /// a slider that should not turn the other way reads this.
    pub inverted: bool,
    /// Pointer x, in the same coordinates as
    /// [`WindowEvent::MouseMove`](crate::WindowEvent::MouseMove).
    pub x: f64,
    /// Pointer y.
    pub y: f64,
    /// Modifier keys held down.
    pub modifiers: Modifiers,
}

impl ScrollEvent {
    /// A wheel turned by `clicks` detents of `line` pixels each, with no phase. The pointer is at
    /// (0, 0) until the queue fills it in.
    ///
    /// ```
    /// use aurea_foundation::{Modifiers, ScrollEvent, ScrollPhase};
    ///
    /// let scroll = ScrollEvent::wheel(0.0, -2.0, 16.0, Modifiers::new());
    /// assert_eq!(scroll.delta_y, -32.0);
    /// assert_eq!(scroll.clicks, Some((0.0, -2.0)));
    /// assert_eq!(scroll.phase, ScrollPhase::Discrete);
    /// ```
    pub fn wheel(clicks_x: f64, clicks_y: f64, line: f64, modifiers: Modifiers) -> Self {
        Self {
            delta_x: clicks_x * line,
            delta_y: clicks_y * line,
            clicks: Some((clicks_x, clicks_y)),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Discrete,
            inverted: false,
            x: 0.0,
            y: 0.0,
            modifiers,
        }
    }

    /// A scroll of `delta_x`, `delta_y` pixels from `source`, in `phase`. No detents, not
    /// inverted, the pointer at (0, 0) and no modifiers; set the rest with
    /// [`clicks`](Self::clicks), [`inverted`](Self::inverted), [`at`](Self::at) and
    /// [`modifiers`](Self::modifiers).
    ///
    /// ```
    /// use aurea_foundation::{ScrollEvent, ScrollPhase, ScrollSource};
    ///
    /// let scroll = ScrollEvent::new(0.0, 12.0, ScrollSource::Touch, ScrollPhase::Moved)
    ///     .inverted(true)
    ///     .at(40.0, 20.0);
    /// assert_eq!((scroll.x, scroll.y, scroll.inverted), (40.0, 20.0, true));
    /// ```
    pub fn new(delta_x: f64, delta_y: f64, source: ScrollSource, phase: ScrollPhase) -> Self {
        Self {
            delta_x,
            delta_y,
            clicks: None,
            source,
            phase,
            inverted: false,
            x: 0.0,
            y: 0.0,
            modifiers: Modifiers::default(),
        }
    }

    /// Sets the wheel detents along x and y.
    #[must_use]
    pub fn clicks(mut self, clicks: Option<(f64, f64)>) -> Self {
        self.clicks = clicks;
        self
    }

    /// Sets whether the system's natural scrolling is on.
    #[must_use]
    pub fn inverted(mut self, inverted: bool) -> Self {
        self.inverted = inverted;
        self
    }

    /// Sets the pointer position.
    #[must_use]
    pub fn at(mut self, x: f64, y: f64) -> Self {
        self.x = x;
        self.y = y;
        self
    }

    /// Sets the modifier keys held down.
    #[must_use]
    pub fn modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// The fingers lifted and the system keeps it going: controls that set a value skip this.
    ///
    /// ```
    /// use aurea_foundation::{Modifiers, ScrollEvent, ScrollPhase};
    ///
    /// let mut scroll = ScrollEvent::wheel(0.0, -1.0, 16.0, Modifiers::new());
    /// assert!(!scroll.is_momentum());
    /// scroll.phase = ScrollPhase::Momentum;
    /// assert!(scroll.is_momentum());
    /// ```
    pub fn is_momentum(&self) -> bool {
        matches!(
            self.phase,
            ScrollPhase::Momentum | ScrollPhase::MomentumEnded
        )
    }
}

/// What made a [`ScrollEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ScrollSource {
    /// A wheel with detents, or a tilt; the system already spaced it out.
    #[default]
    Wheel,
    /// A trackpad or a fine continuous wheel: smooth deltas, with phases and momentum where the
    /// system gives them.
    Trackpad,
    /// Fingers on a touch screen dragging the content.
    Touch,
}

/// Where a [`ScrollEvent`] falls in its gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ScrollPhase {
    /// No gesture: a wheel detent, or a system that gives no phases.
    #[default]
    Discrete,
    /// The fingers started scrolling. Lock an axis here.
    Began,
    /// The fingers moved.
    Moved,
    /// The fingers lifted. Momentum may follow.
    Ended,
    /// The system carries on after the fingers lifted.
    Momentum,
    /// The carry stopped: the scroll is over. Snap to a page here.
    MomentumEnded,
}
