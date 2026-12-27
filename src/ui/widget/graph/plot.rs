//! A plot's data: series, axes and cursors, and the view the user zoomed to.

use crate::render::{Point, Rect};
use crate::ui::component::PlotView;

use super::axis::{Axis, Cursor};
use super::project::Projection;
use super::scale::{Mapping, Range};
use super::series::Series;

/// Where a plot's legend sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum LegendPlacement {
    /// No legend.
    Off,
    /// In the top right, the default.
    #[default]
    TopRight,
    /// In the top left.
    TopLeft,
    /// In the bottom right.
    BottomRight,
    /// In the bottom left.
    BottomLeft,
    /// In rows under the plot, which gets shorter. The cursors with a label are in it too.
    Below,
}

/// A point of a named series, from [`Graph::nearest_point`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SeriesPoint<'g> {
    /// The name of the series.
    pub series: &'g str,
    /// Its x value.
    pub x: f64,
    /// Its y value.
    pub y: f64,
}

/// A plot with axes and any number of series.
#[derive(Debug, Clone)]
pub struct Graph {
    /// The x axis.
    pub x: Axis,
    /// The y axis.
    pub y: Axis,
    /// The series drawn on the plot.
    pub series: Vec<Series>,
    /// Cursors drawn on the plot.
    pub cursors: Vec<Cursor>,
    /// Where the legend of named series sits.
    pub legend: LegendPlacement,
    /// What the user zoomed and panned to, and what is under the pointer.
    pub view: PlotView,
    plot_area: Rect,
    pub(crate) projection: Projection,
}

impl Default for Graph {
    fn default() -> Self {
        Self::new()
    }
}

impl Graph {
    /// A plot with auto axes.
    pub fn new() -> Self {
        Self {
            x: Axis::auto(),
            y: Axis::auto(),
            series: Vec::new(),
            cursors: Vec::new(),
            legend: LegendPlacement::default(),
            view: PlotView::new(),
            plot_area: Rect::default(),
            projection: Projection::default(),
        }
    }

    /// Sets the x axis.
    #[must_use]
    pub fn x(mut self, axis: Axis) -> Self {
        self.x = axis;
        self
    }

    /// Old name of [`x`](Self::x).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `x`")]
    pub fn with_x(self, axis: Axis) -> Self {
        self.x(axis)
    }

    /// Sets the y axis.
    #[must_use]
    pub fn y(mut self, axis: Axis) -> Self {
        self.y = axis;
        self
    }

    /// Old name of [`y`](Self::y).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `y`")]
    pub fn with_y(self, axis: Axis) -> Self {
        self.y(axis)
    }

    /// Sets where the legend sits; [`LegendPlacement::Off`] hides it.
    #[must_use]
    pub fn legend(mut self, legend: LegendPlacement) -> Self {
        self.legend = legend;
        self
    }

    /// Old name of [`legend`](Self::legend).
    #[must_use]
    #[deprecated(since = "0.2.0", note = "use `legend`")]
    pub fn with_legend(self, legend: LegendPlacement) -> Self {
        self.legend(legend)
    }

    /// Adds a series and returns its index.
    pub fn add_series(&mut self, series: Series) -> usize {
        self.series.push(series);
        self.series.len() - 1
    }

    /// The series at `index`, for feeding samples in.
    pub fn series_mut(&mut self, index: usize) -> Option<&mut Series> {
        self.series.get_mut(index)
    }

    /// The series named `name`.
    pub fn series_by_name(&mut self, name: &str) -> Option<&mut Series> {
        self.series.iter_mut().find(|s| s.name == name)
    }

    /// Adds a sample to the series at `index`, if there is one.
    pub fn push(&mut self, index: usize, value: f64) {
        if let Some(series) = self.series.get_mut(index) {
            series.push(value);
        }
    }

    /// Drops the points of every series, keeping the series themselves.
    pub fn clear(&mut self) {
        for series in &mut self.series {
            series.clear();
        }
    }

    /// The plotting area from the last frame, without the axis margins.
    pub fn plot_area(&self) -> Rect {
        self.plot_area
    }

    /// The data value under a pixel.
    pub fn value_at(&self, point: Point) -> Option<(f64, f64)> {
        if self.plot_area.width <= 0.0 || !self.plot_area.contains(point) {
            return None;
        }
        let (x_map, y_map) = self.mappings();
        Some((x_map.value_at(point.x)?, y_map.value_at(point.y)?))
    }

    /// The point nearest `at`, at most `reach` pixels away, of the visible series with a name.
    pub fn nearest_point(&self, at: Point, reach: f32) -> Option<SeriesPoint<'_>> {
        let (x_map, y_map) = self.mappings();
        let mut best: Option<(f32, SeriesPoint<'_>)> = None;
        for series in self
            .series
            .iter()
            .filter(|s| s.visible && !s.name.is_empty())
        {
            for (x, y) in series.points.iter() {
                let (Some(px), Some(py)) = (x_map.place(x).pixel(), y_map.place(y).pixel()) else {
                    continue;
                };
                let d = (px - at.x).hypot(py - at.y);
                if d <= reach && best.is_none_or(|(b, _)| d < b) {
                    let series = &series.name;
                    best = Some((d, SeriesPoint { series, x, y }));
                }
            }
        }
        best.map(|(_, point)| point)
    }

    pub(crate) fn resolve(&mut self, area: Rect) {
        let (data_x, data_y) = if self.x.bounds.needs_data() || self.y.bounds.needs_data() {
            self.data_extent()
        } else {
            (None, None)
        };
        let inside = self.view.within_bounds;
        let x = self.x.resolve(data_x, self.view.x(), inside);
        let y = self.y.resolve(data_y, self.view.y(), inside);
        self.view.set_x(x);
        self.view.set_y(y);
        self.plot_area = area;
    }

    /// The x and y mappings of the last frame: x from the plot area's left edge to its right,
    /// y from its bottom edge up to its top. Each turns a value into a pixel with
    /// [`Mapping::place`] and a pixel back with [`Mapping::value_at`]. Zero-sized before the
    /// first frame.
    pub fn mappings(&self) -> (Mapping, Mapping) {
        let area = self.plot_area;
        (
            Mapping::new(self.x.range(), self.x.scale, area.x, area.right()),
            Mapping::new(self.y.range(), self.y.scale, area.bottom(), area.y),
        )
    }

    fn data_extent(&self) -> (Option<Range>, Option<Range>) {
        let mut x: Option<Range> = None;
        let mut y: Option<Range> = None;
        for (sx, sy) in self
            .series
            .iter()
            .filter(|s| s.visible)
            .filter_map(|s| s.points.extent())
        {
            x = Some(x.map_or(sx, |r| r.union(sx)));
            y = Some(y.map_or(sy, |r| r.union(sy)));
        }
        (x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_at_inverts_the_mapping() {
        let mut graph = Graph::new()
            .x(Axis::fixed(0.0, 10.0))
            .y(Axis::fixed(0.0, 100.0));
        assert_eq!(
            graph.value_at(Point::new(10.0, 10.0)),
            None,
            "not drawn yet"
        );
        graph.resolve(Rect::new(20.0, 10.0, 200.0, 100.0));
        let (x, y) = graph.value_at(Point::new(120.0, 60.0)).expect("inside");
        assert!(
            (x - 5.0).abs() < 1e-6 && (y - 50.0).abs() < 1e-6,
            "{x}, {y}"
        );
        assert_eq!(graph.value_at(Point::new(1.0, 1.0)), None, "in the margin");
    }
}
