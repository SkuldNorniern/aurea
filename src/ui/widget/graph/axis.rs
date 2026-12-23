//! An axis: what range it shows and where its ticks go.

use crate::render::Color;

use super::scale::{Range, Scale};
use super::ticks::{Tick, TickPlan};

/// How an axis decides what range to show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bounds {
    /// A range the caller sets and the plot never changes.
    Fixed(Range),
    /// Grows to hold the data, with `padding` as a fraction of the span.
    Auto {
        /// Margin as a fraction of the span.
        padding: f64,
    },
    /// Follows the newest data, keeping a window this wide.
    Window {
        /// Width of the window in data units.
        span: f64,
    },
}

impl Bounds {
    pub(super) fn needs_data(self) -> bool {
        !matches!(self, Self::Fixed(_))
    }
}

impl Default for Bounds {
    fn default() -> Self {
        Self::Auto { padding: 0.05 }
    }
}

/// One axis of a plot.
#[derive(Debug, Clone)]
pub struct Axis {
    /// How the range is chosen.
    pub bounds: Bounds,
    /// Linear or log scale.
    pub scale: Scale,
    /// Tick spacing and count.
    pub ticks: TickPlan,
    /// Written alongside the axis.
    pub label: String,
    /// Decimal places of the value under the pointer; by default enough for the range in view.
    pub readout_decimals: Option<usize>,
    resolved: Range,
    resolved_ticks: Vec<Tick>,
    ticked: Option<(Range, Scale, TickPlan)>,
}

impl Default for Axis {
    fn default() -> Self {
        Self {
            bounds: Bounds::default(),
            scale: Scale::Linear,
            ticks: TickPlan::default(),
            label: String::new(),
            readout_decimals: None,
            resolved: Range::new(0.0, 1.0),
            resolved_ticks: Vec::new(),
            ticked: None,
        }
    }
}

impl Axis {
    /// An axis pinned to a range.
    pub fn fixed(min: f64, max: f64) -> Self {
        Self {
            bounds: Bounds::Fixed(Range::new(min, max)),
            resolved: Range::new(min, max),
            ..Self::default()
        }
    }

    /// An axis that follows the data.
    pub fn auto() -> Self {
        Self::default()
    }

    /// An axis that keeps a window of the newest data.
    pub fn window(span: f64) -> Self {
        Self {
            bounds: Bounds::Window { span },
            ..Self::default()
        }
    }

    /// Sets the scale.
    pub fn scale(mut self, scale: Scale) -> Self {
        self.scale = scale;
        self
    }

    /// Old name of [`scale`](Self::scale).
    #[deprecated(since = "0.2.0", note = "use `scale`")]
    pub fn with_scale(self, scale: Scale) -> Self {
        self.scale(scale)
    }

    /// Sets the tick plan.
    pub fn ticks(mut self, ticks: TickPlan) -> Self {
        self.ticks = ticks;
        self
    }

    /// Old name of [`ticks`](Self::ticks).
    #[deprecated(since = "0.2.0", note = "use `ticks`")]
    pub fn with_ticks(self, ticks: TickPlan) -> Self {
        self.ticks(ticks)
    }

    /// Sets the label.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Old name of [`label`](Self::label).
    #[deprecated(since = "0.2.0", note = "use `label`")]
    pub fn with_label(self, label: impl Into<String>) -> Self {
        self.label(label)
    }

    /// Fixes the decimal places of the value under the pointer. The readout also takes the tick
    /// labels' suffix and engineering prefix.
    pub fn readout_decimals(mut self, decimals: usize) -> Self {
        self.readout_decimals = Some(decimals);
        self
    }

    /// Old name of [`readout_decimals`](Self::readout_decimals).
    #[deprecated(since = "0.2.0", note = "use `readout_decimals`")]
    pub fn with_readout_decimals(self, decimals: usize) -> Self {
        self.readout_decimals(decimals)
    }

    /// The range currently drawn.
    pub fn range(&self) -> Range {
        self.resolved
    }

    /// Sets the range drawn from `data` and the user's `view`, kept inside the bounds if `inside`.
    /// Returns the view as it was kept.
    pub(super) fn resolve(
        &mut self,
        data: Option<Range>,
        view: Option<Range>,
        inside: bool,
    ) -> Option<Range> {
        let bounds = match self.bounds {
            Bounds::Fixed(range) => range,
            Bounds::Auto { padding } => match data {
                Some(range) => range.padded(padding).or_widened(1.0),
                None => self.resolved,
            },
            Bounds::Window { span } => match data {
                Some(range) => Range::new(range.max - span.abs(), range.max),
                None => self.resolved,
            },
        };
        let view = match view {
            Some(view) if inside => Some(kept_inside(view, bounds)).filter(|kept| *kept != bounds),
            view => view,
        };
        self.resolved = view.unwrap_or(bounds);
        if self.scale == Scale::Log10 && self.resolved.min <= 0.0 {
            let max = if self.resolved.max > 0.0 {
                self.resolved.max
            } else {
                1.0
            };
            self.resolved = Range::new(max / 1000.0, max);
        }
        let stale = self.ticked.as_ref().is_none_or(|(range, scale, plan)| {
            *range != self.resolved || *scale != self.scale || *plan != self.ticks
        });
        if stale {
            self.resolved_ticks = self.ticks.ticks(self.resolved, self.scale);
            self.ticked = Some((self.resolved, self.scale, self.ticks.clone()));
        }
        view
    }

    /// The ticks for the range in use.
    pub fn resolved_ticks(&self) -> &[Tick] {
        &self.resolved_ticks
    }
}

/// A vertical or horizontal line at a value, with a label.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Cursor {
    /// Where it sits, in data values on its own axis.
    pub value: f64,
    /// Vertical cursors sit at an x value, horizontal ones at a y value.
    pub vertical: bool,
    /// `None` takes the style's marker colour.
    pub color: Option<Color>,
    /// Written next to the cursor.
    pub label: String,
}

impl Cursor {
    /// A vertical cursor at `value`.
    pub fn vertical(value: f64) -> Self {
        Self {
            value,
            vertical: true,
            color: None,
            label: String::new(),
        }
    }

    /// A horizontal cursor at `value`.
    pub fn horizontal(value: f64) -> Self {
        Self {
            vertical: false,
            ..Self::vertical(value)
        }
    }

    /// Sets the colour.
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Old name of [`color`](Self::color).
    #[deprecated(since = "0.2.0", note = "use `color`")]
    pub fn with_color(self, color: Color) -> Self {
        self.color(color)
    }

    /// Sets the label.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Old name of [`label`](Self::label).
    #[deprecated(since = "0.2.0", note = "use `label`")]
    pub fn with_label(self, label: impl Into<String>) -> Self {
        self.label(label)
    }
}

/// `view` moved and cut to lie within `bounds`, its direction kept.
fn kept_inside(view: Range, bounds: Range) -> Range {
    let (lo, hi) = (bounds.min.min(bounds.max), bounds.min.max(bounds.max));
    let span = view.span().abs();
    // ends on a bound take the bound itself; a sum lands a rounding off it, or past it
    let (start, end) = if span >= (hi - lo) * (1.0 - 1e-12) {
        (lo, hi)
    } else {
        let start = view.min.min(view.max).max(lo);
        if start + span >= hi {
            ((hi - span).max(lo), hi)
        } else {
            (start, start + span)
        }
    };
    if view.min <= view.max {
        Range::new(start, end)
    } else {
        Range::new(end, start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(mut axis: Axis, data: Option<Range>) -> Axis {
        axis.resolve(data, None, false);
        axis
    }

    #[test]
    fn a_view_kept_inside_stops_at_the_bounds() {
        let mut axis = Axis::fixed(0.0, 10.0);
        let wide = Some(Range::new(-3.0, 13.0));
        assert_eq!(axis.resolve(None, wide, false), wide, "free by default");
        assert_eq!(
            axis.resolve(None, wide, true),
            None,
            "zoomed out to the whole axis"
        );
        assert_eq!(axis.range(), Range::new(0.0, 10.0));
        let left = axis.resolve(None, Some(Range::new(-2.0, 3.0)), true);
        assert_eq!(left, Some(Range::new(0.0, 5.0)));
        let mut reversed = Axis::fixed(10.0, 0.0);
        let right = reversed.resolve(None, Some(Range::new(12.0, 8.0)), true);
        assert_eq!(right, Some(Range::new(10.0, 6.0)));
    }

    #[test]
    fn a_view_kept_inside_ends_on_the_bounds_whatever_they_round_to() {
        let ends = (-20..=20).map(|tenth| f64::from(tenth) / 10.0);
        for lo in ends.clone() {
            for hi in ends.clone().filter(|hi| *hi > lo) {
                let bounds = Range::new(lo, hi);
                // zoomed in at the middle, then out again by the same factor
                let half = (hi - lo) / 2.0 / 1.25 * 1.25;
                let mid = (lo + hi) / 2.0;
                let out = kept_inside(Range::new(mid - half, mid + half), bounds);
                assert_eq!(out, bounds, "{lo} to {hi}");
                let pushed = kept_inside(Range::new(hi - 0.05, hi + 0.05), bounds);
                assert_eq!(pushed.max, hi, "{lo} to {hi}");
            }
        }
    }

    #[test]
    fn an_auto_axis_grows_to_the_data() {
        let axis = resolved(Axis::auto(), Some(Range::new(0.0, 10.0)));
        assert!(axis.range().min < 0.0, "padded below");
        assert!(axis.range().max > 10.0, "padded above");
    }

    #[test]
    fn an_auto_axis_with_no_data_keeps_what_it_had() {
        let mut axis = Axis::fixed(2.0, 8.0);
        axis.bounds = Bounds::Auto { padding: 0.0 };
        assert_eq!(resolved(axis, None).range(), Range::new(2.0, 8.0));
    }

    #[test]
    fn a_fixed_axis_ignores_the_data() {
        let axis = resolved(Axis::fixed(0.0, 1.0), Some(Range::new(-100.0, 100.0)));
        assert_eq!(axis.range(), Range::new(0.0, 1.0));
    }

    #[test]
    fn a_window_axis_follows_the_newest_value() {
        let axis = resolved(Axis::window(10.0), Some(Range::new(0.0, 55.0)));
        assert_eq!(axis.range(), Range::new(45.0, 55.0));
    }

    #[test]
    fn a_flat_auto_axis_is_widened_so_a_constant_signal_shows() {
        let axis = resolved(Axis::auto(), Some(Range::new(5.0, 5.0)));
        assert!(!axis.range().is_degenerate());
        assert!(axis.range().contains(5.0));
    }

    #[test]
    fn a_log_axis_is_lifted_off_zero() {
        let axis = resolved(
            Axis::auto().scale(Scale::Log10),
            Some(Range::new(0.0, 100.0)),
        );
        assert!(axis.range().min > 0.0, "got {:?}", axis.range());
    }

    #[test]
    fn a_zoomed_view_wins_over_the_bounds() {
        let mut axis = Axis::fixed(0.0, 100.0);
        axis.resolve(None, Some(Range::new(10.0, 20.0)), false);
        assert_eq!(axis.range(), Range::new(10.0, 20.0));
    }

    #[test]
    fn ticks_are_made_once_while_the_range_holds() {
        let mut axis = Axis::fixed(0.0, 10.0);
        assert!(axis.resolved_ticks().is_empty(), "none until resolved");
        axis.resolve(None, None, false);
        let first = axis.resolved_ticks().as_ptr();
        assert!(!axis.resolved_ticks().is_empty());
        axis.resolve(None, None, false);
        assert_eq!(axis.resolved_ticks().as_ptr(), first, "kept, not remade");
        axis.resolve(None, Some(Range::new(0.0, 5.0)), false);
        assert!(axis.resolved_ticks().iter().all(|t| t.value <= 5.0));
    }
}
