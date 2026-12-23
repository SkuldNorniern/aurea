//! Zooming and panning a plot's data ranges, and the value under the pointer.

use crate::render::Point;
use crate::ui::frame::Ui;
use crate::ui::graph::{Mapping, Range, Scale};
use crate::ui::state::{Interaction, WidgetId};
use crate::ui::widget::scroll::wheel_steps;
use crate::window::KeyCode;

/// The user's view onto a plot.
///
/// ```
/// use aurea::ui::PlotView;
///
/// let time_series = PlotView::new().x_only();
/// assert!(time_series.zoom_x);
/// assert!(!time_series.zoom_y);
/// assert!(!time_series.is_zoomed());
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct PlotView {
    x: Option<Range>,
    y: Option<Range>,
    drag: Option<Point>,
    hover: Option<(f64, f64)>,
    /// Whether the x axis zooms and pans.
    pub zoom_x: bool,
    /// Whether the y axis zooms and pans.
    pub zoom_y: bool,
    /// How much a wheel unit zooms: the span is multiplied by `e` to the minus this times the
    /// wheel's travel.
    pub wheel_zoom: f32,
    /// Zoom and pan stay within each axis's bounds.
    pub within_bounds: bool,
    /// Set by [`Self::wheel_scrolls`]: the plain wheel pans x instead of zooming.
    wheel_scrolls: bool,
    min_x: Option<f64>,
    min_y: Option<f64>,
}

impl Default for PlotView {
    fn default() -> Self {
        Self::new()
    }
}

const KEY_PAN: f32 = 0.1;
const KEY_ZOOM: f32 = 1.25;

impl PlotView {
    /// The plain wheel scrolls along x, and Ctrl or Cmd with it zooms about the pointer, as a
    /// timeline does. By default the wheel always zooms.
    pub fn wheel_scrolls(mut self) -> Self {
        self.wheel_scrolls = true;
        self
    }

    /// Both axes zoom and pan.
    pub fn new() -> Self {
        let (wheel_zoom, _) = wheel_steps();
        Self {
            x: None,
            y: None,
            drag: None,
            hover: None,
            zoom_x: true,
            zoom_y: true,
            wheel_zoom,
            within_bounds: false,
            wheel_scrolls: false,
            min_x: None,
            min_y: None,
        }
    }

    /// Zooming in stops when x shows `span` data units, keeping the value under the pointer. A
    /// range given to [`Self::set_x`] is widened to it, too. Zero or less lifts the limit.
    ///
    /// On a logarithmic axis the span counts in decades when zooming, so the range stays above
    /// zero. `set_x` knows no axis and widens linearly: leave the limit off for log axes there.
    pub fn min_span_x(mut self, span: f64) -> Self {
        self.min_x = Some(span).filter(|span| span.is_finite() && *span > 0.0);
        self
    }

    /// Like [`Self::min_span_x`], for y.
    pub fn min_span_y(mut self, span: f64) -> Self {
        self.min_y = Some(span).filter(|span| span.is_finite() && *span > 0.0);
        self
    }

    /// Zoom and pan stay within each axis's bounds: zooming out stops at them, and a drag stops
    /// at their ends.
    pub fn within_bounds(mut self) -> Self {
        self.within_bounds = true;
        self
    }

    /// Only x moves: for a time series, where y is better left to the data.
    pub fn x_only(mut self) -> Self {
        self.zoom_y = false;
        self
    }

    /// The x range the user picked, if they zoomed.
    pub fn x(&self) -> Option<Range> {
        self.x
    }

    /// The y range the user picked, if they zoomed.
    pub fn y(&self) -> Option<Range> {
        self.y
    }

    /// Shows `range` of x, or the axis's bounds with `None` or a NaN or infinite end.
    pub fn set_x(&mut self, range: Option<Range>) {
        self.x = range
            .filter(|range| range.min.is_finite() && range.max.is_finite())
            .map(|range| centered(range, self.min_x));
    }

    /// Like [`Self::set_x`], for y.
    pub fn set_y(&mut self, range: Option<Range>) {
        self.y = range
            .filter(|range| range.min.is_finite() && range.max.is_finite())
            .map(|range| centered(range, self.min_y));
    }

    /// Whether either axis is zoomed or panned away from its bounds.
    pub fn is_zoomed(&self) -> bool {
        self.x.is_some() || self.y.is_some()
    }

    /// Old name of [`is_zoomed`](Self::is_zoomed).
    #[deprecated(since = "0.2.0", note = "use `is_zoomed`")]
    pub fn zoomed(&self) -> bool {
        self.is_zoomed()
    }

    /// The data value under the pointer, from the last frame it was over the plot.
    pub fn hovered(&self) -> Option<(f64, f64)> {
        self.hover
    }

    /// Back to what the axes' bounds say.
    pub fn reset(&mut self) {
        self.x = None;
        self.y = None;
    }

    /// Takes this frame's input on a plot drawn with `maps`. A double click on part 0 resets the
    /// view. Returns whether the range changed.
    pub fn follow<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        input: Interaction,
        maps: (Mapping, Mapping),
    ) -> bool {
        let pointer = ui.pointer();
        self.hover = pointer
            .filter(|_| input.hovered)
            .and_then(|at| Some((maps.0.value_at(at.x)?, maps.1.value_at(at.y)?)));
        let before = (self.x, self.y);
        if ui.press(id, 0).is_some_and(|press| press.clicks >= 2) {
            self.reset();
        } else {
            if input.hovered {
                self.wheel(ui, pointer, maps);
            }
            self.drag_with(input.held.then_some(pointer).flatten(), maps);
            if input.focused {
                self.keys(ui, maps);
            }
        }
        (self.x, self.y) != before
    }

    fn wheel<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        at: Option<Point>,
        maps: (Mapping, Mapping),
    ) {
        let Some(at) = at else {
            return;
        };
        let dy = ui.take_scroll_delta().y;
        if dy == 0.0 {
            return;
        }
        let factor = (-dy * self.wheel_zoom).exp();
        let modifiers = ui.modifiers();
        if self.wheel_scrolls && !modifiers.ctrl && !modifiers.meta {
            let (_, pan) = wheel_steps();
            self.pan(maps.0, maps.1, dy * pan, 0.0);
        } else if modifiers.shift {
            self.zoom_y_at(maps.1, at.y, factor);
        } else {
            self.zoom_x_at(maps.0, at.x, factor);
        }
    }

    fn drag_with(&mut self, at: Option<Point>, (x_map, y_map): (Mapping, Mapping)) {
        let Some(at) = at else {
            self.drag = None;
            return;
        };
        if let Some(last) = self.drag {
            self.pan(x_map, y_map, at.x - last.x, at.y - last.y);
        }
        self.drag = Some(at);
    }

    fn keys<Id: WidgetId>(&mut self, ui: &Ui<'_, Id>, (x_map, y_map): (Mapping, Mapping)) {
        let (x0, x1) = (x_map.pixel_start(), x_map.pixel_end());
        let (y0, y1) = (y_map.pixel_start(), y_map.pixel_end());
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (w, h) = ((x1 - x0).abs(), (y1 - y0).abs());
        for (key, _) in ui.keys() {
            match key {
                KeyCode::Equals => {
                    self.zoom_x_at(x_map, cx, 1.0 / KEY_ZOOM);
                    self.zoom_y_at(y_map, cy, 1.0 / KEY_ZOOM);
                }
                KeyCode::Minus => {
                    self.zoom_x_at(x_map, cx, KEY_ZOOM);
                    self.zoom_y_at(y_map, cy, KEY_ZOOM);
                }
                KeyCode::Left => self.pan(x_map, y_map, w * KEY_PAN, 0.0),
                KeyCode::Right => self.pan(x_map, y_map, -w * KEY_PAN, 0.0),
                KeyCode::Up => self.pan(x_map, y_map, 0.0, h * KEY_PAN),
                KeyCode::Down => self.pan(x_map, y_map, 0.0, -h * KEY_PAN),
                KeyCode::Home => self.reset(),
                _ => {}
            }
        }
    }

    fn zoom_x_at(&mut self, map: Mapping, at: f32, factor: f32) {
        if self.zoom_x {
            self.x = zoomed(map, at, factor, self.min_x).or(self.x);
        }
    }

    fn zoom_y_at(&mut self, map: Mapping, at: f32, factor: f32) {
        if self.zoom_y {
            self.y = zoomed(map, at, factor, self.min_y).or(self.y);
        }
    }

    fn pan(&mut self, x_map: Mapping, y_map: Mapping, dx: f32, dy: f32) {
        if self.zoom_x && dx != 0.0 {
            self.x = shifted(x_map, -dx).or(self.x);
        }
        if self.zoom_y && dy != 0.0 {
            self.y = shifted(y_map, -dy).or(self.y);
        }
    }
}

/// The range zoomed by `factor` about the pixel `at`. A step so strong both edges land on one
/// pixel is weakened until a range is left, so it zooms as far as it can rather than not at all.
/// A zoom in stops at `least` data units, with the value under `at` kept where it was.
fn zoomed(map: Mapping, at: f32, factor: f32, least: Option<f64>) -> Option<Range> {
    let (lo, hi) = (map.pixel_start(), map.pixel_end());
    let mut weak = factor;
    let range = loop {
        let range = span(map, at + (lo - at) * weak, at + (hi - at) * weak);
        if range.is_some() || !(f32::MIN_POSITIVE..1.0).contains(&weak) {
            break range;
        }
        weak = (weak * 2.0).min(1.0);
    };
    let (Some(least), true) = (least, factor < 1.0) else {
        return range;
    };
    let (old, value) = (span(map, lo, hi)?, map.value_at(at)?);
    let held = f64::from((at - lo) / (hi - lo));
    // A logarithmic axis counts the limit in decades and widens in them, so the ends stay above zero.
    let log = map.scale() == Scale::Log10;
    let (old, value, narrow) = if log {
        let narrow = range.map(|r| (r.min, r.max));
        let decades =
            |a: f64, b: f64| (a > 0.0 && b > 0.0).then(|| Range::new(a.log10(), b.log10()));
        let narrow = narrow.and_then(|(a, b)| decades(a, b));
        (
            decades(old.min, old.max)?,
            (value > 0.0).then(|| value.log10())?,
            narrow,
        )
    } else {
        (old, value, range)
    };
    if old.span().abs() <= least {
        return None;
    }
    let narrow = narrow.unwrap_or(Range::new(value, value));
    if narrow.span().abs() >= least {
        return range;
    }
    let by = old.span().signum() * least;
    let wide = Range::new(value - by * held, value + by * (1.0 - held));
    let wide = if log {
        Range::new(10f64.powf(wide.min), 10f64.powf(wide.max))
    } else {
        wide
    };
    (wide.min.is_finite() && wide.max.is_finite() && (!log || wide.min > 0.0)).then_some(wide)
}

/// `range` widened about its middle to `least` data units, if it is narrower.
fn centered(range: Range, least: Option<f64>) -> Range {
    match least {
        Some(least) if range.span().is_finite() && range.span().abs() < least => {
            let mid = (range.min + range.max) / 2.0;
            let half = range.span().signum() * least / 2.0;
            Range::new(mid - half, mid + half)
        }
        _ => range,
    }
}

fn shifted(map: Mapping, by: f32) -> Option<Range> {
    let (lo, hi) = (map.pixel_start(), map.pixel_end());
    span(map, lo + by, hi + by)
}

/// The values at two edge pixels, in the mapping's order, so a reversed axis stays reversed.
fn span(map: Mapping, lo: f32, hi: f32) -> Option<Range> {
    let range = Range::new(map.value_at(lo)?, map.value_at(hi)?);
    (range.min.is_finite() && range.max.is_finite() && !range.is_degenerate()).then_some(range)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Rect;
    use crate::ui::graph::Scale;
    use crate::ui::rig::Rig;
    use crate::ui::state::Sense;

    fn x_map(min: f64, max: f64) -> Mapping {
        Mapping::new(Range::new(min, max), Scale::Linear, 0.0, 100.0)
    }

    fn close(a: Range, b: Range) -> bool {
        (a.min - b.min).abs() < 1e-6 && (a.max - b.max).abs() < 1e-6
    }

    #[test]
    fn zooming_keeps_the_value_under_the_pointer() {
        let map = x_map(0.0, 100.0);
        let range = zoomed(map, 25.0, 0.5, None).expect("zoomed");
        assert!(close(range, Range::new(12.5, 62.5)), "got {range:?}");
    }

    #[test]
    fn a_step_too_strong_for_the_pixels_still_zooms_in() {
        let map = x_map(0.0, 100.0);
        let range = zoomed(map, 50.0, 1e-12, None).expect("zoomed");
        assert!(range.min >= 0.0 && range.max <= 100.0 && range.span() < 1.0);
        assert!(range.min <= 50.0 && range.max >= 50.0, "about the pointer");
    }

    #[test]
    fn zooming_in_stops_at_the_least_span_about_the_pointer() {
        let map = x_map(0.0, 100.0);
        let range = zoomed(map, 25.0, 0.01, Some(5.0)).expect("zoomed");
        assert!(close(range, Range::new(23.75, 28.75)), "got {range:?}");
        let strong = zoomed(map, 25.0, 1e-12, Some(5.0)).expect("zoomed");
        assert!(close(strong, Range::new(23.75, 28.75)), "got {strong:?}");
        assert!(zoomed(x_map(23.75, 28.75), 25.0, 0.5, Some(5.0)).is_none());
        let out = zoomed(x_map(23.75, 28.75), 25.0, 2.0, Some(5.0)).expect("out");
        assert!(out.span() > 5.0, "zooming out is free");
        let reversed = zoomed(x_map(100.0, 0.0), 25.0, 0.01, Some(5.0)).expect("zoomed");
        assert!(
            close(reversed, Range::new(76.25, 71.25)),
            "got {reversed:?}"
        );
    }

    #[test]
    fn a_log_axis_zooms_in_decades_and_stays_above_zero() {
        let map = Mapping::new(Range::new(1.0, 1000.0), Scale::Log10, 0.0, 300.0);
        for least in [0.5, 500.0] {
            if let Some(range) = zoomed(map, 90.0, 0.01, Some(least)) {
                assert!(
                    range.min > 0.0 && range.max > range.min,
                    "{least}: {range:?}"
                );
            }
        }
        let range = zoomed(map, 90.0, 0.01, Some(0.5)).expect("zoomed");
        assert!(
            (range.max.log10() - range.min.log10() - 0.5).abs() < 1e-9,
            "{range:?}"
        );
        let value = map.value_at(90.0).expect("value");
        assert!(
            range.min < value && value < range.max,
            "the pointer's value stays"
        );
    }

    #[test]
    fn set_x_widens_a_range_that_is_too_narrow() {
        let mut view = PlotView::new().min_span_x(4.0);
        view.set_x(Some(Range::new(10.0, 11.0)));
        assert!(close(view.x().expect("set"), Range::new(8.5, 12.5)));
        view.set_x(Some(Range::new(0.0, 10.0)));
        assert_eq!(view.x(), Some(Range::new(0.0, 10.0)));
        view.set_y(Some(Range::new(1.0, 1.0001)));
        assert_eq!(view.y(), Some(Range::new(1.0, 1.0001)), "y has no limit");
    }

    #[test]
    fn panning_moves_the_range_against_the_drag() {
        let map = x_map(0.0, 100.0);
        let range = shifted(map, -10.0).expect("moved");
        assert!(close(range, Range::new(-10.0, 90.0)), "got {range:?}");
    }

    #[test]
    fn a_reversed_axis_stays_reversed() {
        let map = x_map(10.0, 0.0);
        let zoom = zoomed(map, 50.0, 0.5, None).expect("zoomed");
        assert!(close(zoom, Range::new(7.5, 2.5)), "got {zoom:?}");
        let pan = shifted(map, -10.0).expect("moved");
        assert!(close(pan, Range::new(11.0, 1.0)), "got {pan:?}");
    }

    #[test]
    fn a_log_axis_zooms_by_decades() {
        let map = Mapping::new(Range::new(1.0, 1000.0), Scale::Log10, 0.0, 300.0);
        let range = zoomed(map, 0.0, 2.0 / 3.0, None).expect("zoomed");
        assert!(close(range, Range::new(1.0, 100.0)), "got {range:?}");
    }

    #[test]
    fn a_scrolling_wheel_pans_and_zooms_only_with_ctrl() {
        let map = x_map(0.0, 100.0);
        let rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        let mut rig = Rig::<u8>::new(1000, 1000);
        let mut view = PlotView::new().x_only().wheel_scrolls();
        view.zoom_x_at(map, 50.0, 0.5);
        let span = |r: Range| r.max - r.min;
        let before = view.x().expect("zoomed");
        rig.frame(|ui| ui.interact(1, 0, rect, Sense::Hover, true));
        rig.wheel(50.0, 50.0, 0.0, -1.0);
        rig.frame(|ui| {
            let input = ui.interact(1, 0, rect, Sense::Hover, true);
            let shown = x_map(before.min, before.max);
            view.follow(ui, 1, input, (shown, shown));
        });
        let after = view.x().expect("still zoomed");
        assert!(
            (span(after) - span(before)).abs() < 1e-6,
            "a pan keeps the span"
        );
        assert_ne!(after.min, before.min, "and moves");
    }
}
