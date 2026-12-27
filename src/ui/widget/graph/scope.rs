//! An oscilloscope's capture.

use crate::render::{Color, Rect};

use super::axis::Axis;
use super::buffer::SampleBuffer;
use super::numeric::count_to_f64;
use super::project::Projection;
use super::scale::{Mapping, Range};
use super::ticks::{Tick, TickPlan};

/// Which way the signal has to cross the level to fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TriggerEdge {
    /// Below the level, then at or above it.
    #[default]
    Rising,
    /// Above the level, then at or below it.
    Falling,
    /// Either direction.
    Either,
}

/// What to draw when the trigger does not fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TriggerMode {
    /// Draw the newest samples anyway, so a dead input still shows a trace.
    #[default]
    Auto,
    /// Hold the last triggered capture.
    Normal,
    /// Capture once, then stop.
    Single,
}

/// When to start the drawn window.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Trigger {
    /// Whether the trigger is used at all.
    pub enabled: bool,
    /// The value the signal has to cross.
    pub level: f64,
    /// Which crossing fires it.
    pub edge: TriggerEdge,
    /// What is drawn when it does not fire.
    pub mode: TriggerMode,
    /// Which channel is watched, by index.
    pub source: usize,
    /// Fraction of the window shown before the trigger point, 0 to 1.
    pub position: f64,
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            enabled: false,
            level: 0.0,
            edge: TriggerEdge::Rising,
            mode: TriggerMode::Auto,
            source: 0,
            position: 0.5,
        }
    }
}

impl Trigger {
    /// Fires on a rising crossing of `level`.
    pub fn rising(level: f64) -> Self {
        Self {
            enabled: true,
            level,
            edge: TriggerEdge::Rising,
            ..Self::default()
        }
    }

    /// Fires on a falling crossing of `level`.
    pub fn falling(level: f64) -> Self {
        Self {
            enabled: true,
            level,
            edge: TriggerEdge::Falling,
            ..Self::default()
        }
    }

    /// Sets what is drawn when the trigger does not fire.
    #[must_use]
    pub fn mode(mut self, mode: TriggerMode) -> Self {
        self.mode = mode;
        self
    }

    /// Old name of [`mode`](Self::mode).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `mode`")]
    pub fn with_mode(self, mode: TriggerMode) -> Self {
        self.mode(mode)
    }

    /// Sets the channel watched, by index.
    #[must_use]
    pub fn source(mut self, source: usize) -> Self {
        self.source = source;
        self
    }

    /// Old name of [`source`](Self::source).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `source`")]
    pub fn with_source(self, source: usize) -> Self {
        self.source(source)
    }

    /// Where the trigger point sits across the window, 0 to 1.
    #[must_use]
    pub fn position(mut self, position: f64) -> Self {
        self.position = position.clamp(0.0, 1.0);
        self
    }

    /// Old name of [`position`](Self::position).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `position`")]
    pub fn with_position(self, position: f64) -> Self {
        self.position(position)
    }

    fn fires(&self, previous: f64, current: f64) -> bool {
        let rising = previous < self.level && current >= self.level;
        let falling = previous > self.level && current <= self.level;
        match self.edge {
            TriggerEdge::Rising => rising,
            TriggerEdge::Falling => falling,
            TriggerEdge::Either => rising || falling,
        }
    }
}

/// How much time the screen covers.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Timebase {
    /// Seconds across one horizontal division.
    pub seconds_per_division: f64,
    /// How many divisions across.
    pub divisions: usize,
    /// How often samples arrive.
    pub sample_rate: f64,
}

impl Default for Timebase {
    fn default() -> Self {
        Self {
            seconds_per_division: 0.001,
            divisions: 10,
            sample_rate: 48_000.0,
        }
    }
}

impl Timebase {
    /// A timebase at `seconds_per_division`, sampling at `sample_rate`.
    pub fn new(seconds_per_division: f64, sample_rate: f64) -> Self {
        Self {
            seconds_per_division,
            sample_rate,
            ..Self::default()
        }
    }

    /// Seconds across the whole screen.
    pub fn window_seconds(&self) -> f64 {
        self.seconds_per_division * count_to_f64(self.divisions)
    }

    /// How many samples fill the screen, at least one.
    pub fn window_samples(&self) -> usize {
        let samples = self.window_seconds() * self.sample_rate;
        if !samples.is_finite() || samples <= 1.0 {
            return 1;
        }
        super::numeric::f64_to_count(samples.min(1e9))
    }

    /// Seconds between one sample and the next.
    pub fn sample_interval(&self) -> f64 {
        if self.sample_rate <= 0.0 || !self.sample_rate.is_finite() {
            return 0.0;
        }
        1.0 / self.sample_rate
    }
}

/// One input.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Channel {
    /// Channel name.
    pub name: String,
    /// Everything captured, not just what fits on screen.
    pub samples: SampleBuffer,
    /// Value across one vertical division.
    pub volts_per_division: f64,
    /// Shifts the trace up or down, in volts.
    pub offset: f64,
    /// Colour of the trace, or the palette's next one when unset.
    pub color: Option<Color>,
    /// Whether the channel is drawn.
    pub visible: bool,
}

impl Channel {
    /// A channel holding `capacity` samples.
    pub fn with_capacity(name: impl Into<String>, capacity: usize) -> Self {
        Self {
            name: name.into(),
            samples: SampleBuffer::with_capacity(capacity),
            volts_per_division: 1.0,
            offset: 0.0,
            color: None,
            visible: true,
        }
    }

    /// A channel with room for a few screens of samples.
    pub fn new(name: impl Into<String>) -> Self {
        Self::with_capacity(name, 4096)
    }

    /// Sets the volts per vertical division.
    #[must_use]
    pub fn volts_per_division(mut self, volts: f64) -> Self {
        self.volts_per_division = volts;
        self
    }

    /// Old name of [`volts_per_division`](Self::volts_per_division).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `volts_per_division`")]
    pub fn with_volts_per_division(self, volts: f64) -> Self {
        self.volts_per_division(volts)
    }

    /// Sets the vertical offset, in volts.
    #[must_use]
    pub fn offset(mut self, offset: f64) -> Self {
        self.offset = offset;
        self
    }

    /// Old name of [`offset`](Self::offset).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `offset`")]
    pub fn with_offset(self, offset: f64) -> Self {
        self.offset(offset)
    }

    /// Sets an explicit colour.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Old name of [`color`](Self::color).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `color`")]
    pub fn with_color(self, color: Color) -> Self {
        self.color(color)
    }

    /// Sets whether the channel is drawn.
    #[must_use]
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Old name of [`visible`](Self::visible).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `visible`")]
    pub fn with_visible(self, visible: bool) -> Self {
        self.visible(visible)
    }

    /// Adds one sample.
    pub fn push(&mut self, value: f64) {
        self.samples.push(value);
    }

    /// Adds many samples in order.
    pub fn extend(&mut self, values: impl IntoIterator<Item = f64>) {
        self.samples.extend(values);
    }
}

/// An oscilloscope over one or more channels.
#[derive(Debug, Clone)]
pub struct Scope {
    /// The inputs, by index.
    pub channels: Vec<Channel>,
    /// Horizontal scale and sample rate.
    pub timebase: Timebase,
    /// When to start the drawn window.
    pub trigger: Trigger,
    /// Divisions above and below the centre line.
    pub vertical_divisions: usize,
    last_trigger: Option<usize>,
    frozen: Option<Vec<Vec<f64>>>,
    single_done: bool,
    default_capacity: usize,
    x: Axis,
    y: Axis,
    pub(crate) projection: Projection,
}

impl Scope {
    /// A scope whose channels each hold `capacity` samples.
    pub fn new(capacity: usize) -> Self {
        Self {
            channels: Vec::new(),
            timebase: Timebase::default(),
            trigger: Trigger::default(),
            vertical_divisions: 4,
            last_trigger: None,
            frozen: None,
            single_done: false,
            default_capacity: capacity,
            x: Axis::default().ticks(graticule("s")),
            y: Axis::default().ticks(graticule("V")),
            projection: Projection::default(),
        }
    }

    /// Adds a channel named `name` holding the scope's default capacity, and hands back its index.
    pub fn add_input(&mut self, name: impl Into<String>) -> usize {
        let capacity = self.default_capacity;
        self.add_channel(Channel::with_capacity(name, capacity))
    }

    /// Adds a channel and hands back its index.
    pub fn add_channel(&mut self, channel: Channel) -> usize {
        self.channels.push(channel);
        self.channels.len() - 1
    }

    /// The channel at `index`.
    pub fn channel_mut(&mut self, index: usize) -> Option<&mut Channel> {
        self.channels.get_mut(index)
    }

    /// Adds a sample to the channel at `index`.
    pub fn push(&mut self, index: usize, value: f64) {
        if let Some(channel) = self.channels.get_mut(index) {
            channel.push(value);
        }
    }

    /// Clears every channel and forgets the last trigger.
    pub fn clear(&mut self) {
        for channel in &mut self.channels {
            channel.samples.clear();
        }
        self.last_trigger = None;
        self.frozen = None;
    }

    /// Re-arms a single-shot capture.
    pub fn arm(&mut self) {
        self.single_done = false;
        self.last_trigger = None;
        self.frozen = None;
    }

    fn freeze_sweep(&mut self, window: usize) {
        self.single_done = true;
        self.frozen = Some(
            self.channels
                .iter()
                .map(|channel| {
                    let (start, take) = self.window_for(channel, window);
                    let (head, tail) = channel.samples.range(start, take);
                    head.iter().chain(tail).copied().collect()
                })
                .collect(),
        );
    }

    /// The samples channel `index` is showing: the frozen sweep if a single shot caught one,
    /// otherwise whatever the live window holds.
    pub fn sweep_samples(&self, index: usize, window: usize) -> Vec<f64> {
        if let Some(frozen) = &self.frozen {
            return frozen.get(index).cloned().unwrap_or_default();
        }
        let Some(channel) = self.channels.get(index) else {
            return Vec::new();
        };
        let (start, take) = self.window_for(channel, window);
        let (head, tail) = channel.samples.range(start, take);
        head.iter().chain(tail).copied().collect()
    }

    /// Whether a single-shot capture has fired and stopped.
    pub fn is_stopped(&self) -> bool {
        self.trigger.mode == TriggerMode::Single && self.single_done
    }

    fn vertical_range(&self) -> Range {
        let divisions = count_to_f64(self.vertical_divisions.max(1));
        let mut half = 0.0f64;
        for channel in self.channels.iter().filter(|c| c.visible) {
            half = half.max(channel.volts_per_division.abs() * divisions);
        }
        if half <= 0.0 {
            half = 1.0;
        }
        Range::new(-half, half)
    }

    fn find_trigger(&self, channel: &Channel, window: usize) -> Option<usize> {
        if !self.trigger.enabled || channel.samples.len() < 2 {
            return None;
        }
        let len = channel.samples.len();
        let before = super::numeric::f64_to_count(
            count_to_f64(window) * self.trigger.position.clamp(0.0, 1.0),
        );
        let after = window.saturating_sub(before);

        let newest_usable = len.saturating_sub(after).min(len - 1);
        let mut index = newest_usable;
        while index > before.max(1) {
            let (Some(previous), Some(current)) =
                (channel.samples.get(index - 1), channel.samples.get(index))
            else {
                index -= 1;
                continue;
            };
            if self.trigger.fires(previous, current) {
                return Some(index - before);
            }
            index -= 1;
        }
        None
    }

    fn window_for(&self, channel: &Channel, window: usize) -> (usize, usize) {
        let len = channel.samples.len();
        let take = window.min(len);

        if self.is_stopped() {
            let start = self.last_trigger.unwrap_or(0);
            return (start.min(len.saturating_sub(take)), take);
        }

        match self.find_trigger(channel, window) {
            Some(start) => (start.min(len.saturating_sub(take)), take),
            None => match self.trigger.mode {
                TriggerMode::Auto | TriggerMode::Single => (len.saturating_sub(take), take),
                TriggerMode::Normal => match self.last_trigger {
                    Some(start) => (start.min(len.saturating_sub(take)), take),
                    None => (len.saturating_sub(take), take),
                },
            },
        }
    }

    pub(crate) fn settle(&mut self) {
        let window = self.timebase.window_samples();
        if self.trigger.enabled && !self.is_stopped() {
            let source = self.channels.get(self.trigger.source).filter(|c| c.visible);
            if let Some(start) = source.and_then(|channel| self.find_trigger(channel, window)) {
                self.last_trigger = Some(start);
            }
        }
        if self.trigger.mode == TriggerMode::Single
            && self.last_trigger.is_some()
            && !self.single_done
        {
            self.freeze_sweep(window);
        }
    }

    pub(crate) fn sweep(&self, index: usize) -> (&[f64], &[f64]) {
        if let Some(frozen) = &self.frozen {
            return (frozen.get(index).map_or(&[][..], Vec::as_slice), &[]);
        }
        let Some(channel) = self.channels.get(index) else {
            return (&[], &[]);
        };
        let (start, take) = self.window_for(channel, self.timebase.window_samples());
        channel.samples.range(start, take)
    }

    pub(crate) fn graticule(&mut self, area: Rect) -> (Mapping, Mapping) {
        let vertical = self.vertical_range();
        let seconds = self.timebase.window_seconds();
        self.x.ticks.even_divisions = Some(self.timebase.divisions);
        self.y.ticks.even_divisions = Some(self.vertical_divisions * 2);
        self.x.resolve(None, Some(Range::new(0.0, seconds)), false);
        self.y.resolve(None, Some(vertical), false);
        let x_map = Mapping::new(self.x.range(), self.x.scale, area.x, area.right());
        let y_map = Mapping::new(self.y.range(), self.y.scale, area.bottom(), area.y);
        (x_map, y_map)
    }

    pub(crate) fn ticks(&self) -> (&[Tick], &[Tick]) {
        (self.x.resolved_ticks(), self.y.resolved_ticks())
    }
}

fn graticule(unit: &str) -> TickPlan {
    TickPlan::default().engineering(true).suffix(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope_with(samples: &[f64]) -> Scope {
        let mut scope = Scope::new(1024);
        let mut channel = Channel::with_capacity("CH1", 1024);
        channel.extend(samples.iter().copied());
        scope.add_channel(channel);
        scope
    }

    #[test]
    fn every_trigger_position_finds_a_crossing() {
        let samples: Vec<f64> = (0..64)
            .map(|i| if (i / 4) % 2 == 0 { -1.0 } else { 1.0 })
            .collect();

        for tenth in 0..=10 {
            let mut scope = scope_with(&samples);
            let position = f64::from(tenth) / 10.0;
            scope.trigger = Trigger::rising(0.0).position(position);

            assert!(
                scope.find_trigger(&scope.channels[0], 8).is_some(),
                "no crossing found at position {position}"
            );
        }
    }

    #[test]
    fn a_stopped_single_shot_holds_its_sweep() {
        let samples: Vec<f64> = (0..64)
            .map(|i| if (i / 4) % 2 == 0 { -1.0 } else { 1.0 })
            .collect();
        let mut scope = scope_with(&samples);
        scope.trigger = Trigger::rising(0.0).mode(TriggerMode::Single);

        scope.last_trigger = Some(12);
        scope.single_done = true;
        assert!(scope.is_stopped());

        let before = scope.window_for(&scope.channels[0], 8);

        for value in 0..32 {
            scope.push(0, f64::from(value % 2) * 2.0 - 1.0);
        }
        let after = scope.window_for(&scope.channels[0], 8);

        assert_eq!(before, after, "a stopped sweep should not follow new data");
    }

    #[test]
    fn arming_lets_a_single_shot_track_again() {
        let samples: Vec<f64> = (0..64)
            .map(|i| if (i / 4) % 2 == 0 { -1.0 } else { 1.0 })
            .collect();
        let mut scope = scope_with(&samples);
        scope.trigger = Trigger::rising(0.0).mode(TriggerMode::Single);
        scope.last_trigger = Some(12);
        scope.single_done = true;

        scope.arm();

        assert!(!scope.is_stopped());
        assert!(
            scope.find_trigger(&scope.channels[0], 8).is_some(),
            "an armed scope searches again"
        );
    }

    #[test]
    fn a_flat_signal_never_triggers() {
        let mut scope = scope_with(&[0.5; 64]);
        scope.trigger = Trigger::rising(0.0);

        assert_eq!(scope.find_trigger(&scope.channels[0], 8), None);
    }

    #[test]
    fn a_window_wider_than_the_capture_is_clamped() {
        let mut scope = scope_with(&[1.0, 2.0, 3.0]);
        scope.trigger.enabled = false;

        let (start, take) = scope.window_for(&scope.channels[0], 100);
        assert_eq!((start, take), (0, 3));
    }
}
