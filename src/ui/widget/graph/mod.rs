//! Plots and scopes.

mod axis;
mod buffer;
mod numeric;
mod plot;
pub mod prelude;
mod project;
pub mod quick;
mod scale;
mod scope;
mod scope_view;
mod series;
mod ticks;

pub use axis::{Axis, Bounds, Cursor};
pub use buffer::SampleBuffer;
pub use plot::{Graph, LegendPlacement, SeriesPoint};
pub use project::Projection;
pub(crate) use project::bar_width;
pub use scale::{Mapping, Placed, Range, Scale};
pub use scope::{Channel, Scope, Timebase, Trigger, TriggerEdge, TriggerMode};
pub use scope_view::{ScopeStyle, ScopeView};
pub use series::{Plot, PointIter, Points, Series};
pub(crate) use ticks::engineering;
pub use ticks::{Tick, TickPlan};

use std::borrow::Cow;

use super::Widget;
use crate::AureaResult;
use crate::render::{Color, Point, Rect};
use crate::ui::component::FocusRing;
use crate::ui::frame::{Align, Response, Ui, line_pitch};
use crate::ui::paint::{
    AxisMarks, AxisSide, AxisStyle, Component, GridLines, GridStyle, Label, Legend, LegendEntry,
    Marker, Stroke, Trace,
};
use crate::ui::state::{Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::CursorIcon;

/// Space around the plotting area, for the axes and their labels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Margin {
    /// Space on the left.
    pub left: f32,
    /// Space on the right.
    pub right: f32,
    /// Space above.
    pub top: f32,
    /// Space below.
    pub bottom: f32,
}

impl Margin {
    /// Creates a margin with the given sides.
    pub const fn new(left: f32, right: f32, top: f32, bottom: f32) -> Self {
        Self {
            left,
            right,
            top,
            bottom,
        }
    }

    /// The same margin on every side.
    pub const fn uniform(size: f32) -> Self {
        Self::new(size, size, size, size)
    }

    /// `rect` with the margin taken off, never less than nothing.
    pub fn inside(&self, rect: Rect) -> Rect {
        Rect::new(
            rect.x + self.left,
            rect.y + self.top,
            (rect.width - self.left - self.right).max(0.0),
            (rect.height - self.top - self.bottom).max(0.0),
        )
    }
}

/// How a graph looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct GraphStyle {
    /// Behind everything, margins included.
    pub background: Option<Color>,
    /// Behind the plotting area only.
    pub plot_background: Option<Color>,
    /// Frame around the graph.
    pub border: Option<Stroke>,
    /// Grid lines.
    pub grid: GridStyle,
    /// X axis style.
    pub x_axis: AxisStyle,
    /// Y axis style.
    pub y_axis: AxisStyle,
    /// Space around the plot area.
    pub margin: Margin,
    /// Corner radius of the background and border.
    pub radius: f32,
    /// Colours handed out, in order, to series that do not pick one.
    pub palette: [Color; 6],
    /// Cursors that do not pick a colour.
    pub marker: Color,
    /// The lines through the pointer while it is over the plot.
    pub crosshair: Option<Stroke>,
    /// The value under the pointer, written in the plot's top right.
    pub readout: Option<Color>,
    /// The legend's text; the graph's [`LegendPlacement`] places it, and `None` hides it.
    pub legend: Option<Color>,
}

crate::ui::builders::builders!(GraphStyle {
    background: Option<Color>,
    plot_background: Option<Color>,
    border: Option<Stroke>,
    grid: GridStyle,
    x_axis: AxisStyle,
    y_axis: AxisStyle,
    margin: Margin,
    radius: f32,
    palette: [Color; 6],
    marker: Color,
    crosshair: Option<Stroke>,
    readout: Option<Color>,
    legend: Option<Color>,
});

impl GraphStyle {
    /// Default style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        let axis = AxisStyle {
            line: Some(Stroke::new(p.border, 1.0)),
            tick: Some(Stroke::new(p.border, 1.0)),
            tick_length: 4.0,
            minor_tick_length: 2.0,
            label: Some(p.dim),
            label_gap: 4.0,
        };
        Self {
            background: Some(p.surface),
            plot_background: Some(p.background),
            border: Some(Stroke::new(p.border, 1.0)),
            grid: GridStyle {
                major: Stroke::new(p.text.fade(0.12), 1.0),
                minor: Stroke::new(p.text.fade(0.06), 1.0),
                zero: Some(Stroke::new(p.text.fade(0.3), 1.0)),
                vertical: true,
                horizontal: true,
            },
            x_axis: axis,
            y_axis: axis,
            margin: Margin::new(52.0, 12.0, 12.0, 28.0),
            radius: theme.radius,
            palette: [
                p.accent,
                p.warning,
                p.success,
                p.danger,
                Color::rgb(190, 160, 255),
                Color::rgb(120, 230, 225),
            ],
            marker: p.warning,
            crosshair: Some(Stroke::new(p.dim.fade(0.5), 1.0)),
            readout: Some(p.text),
            legend: Some(p.text),
        }
    }

    /// Nothing but the trace: no grid, axes, border or background.
    pub fn bare(theme: &Theme) -> Self {
        let none = AxisStyle {
            line: None,
            tick: None,
            label: None,
            ..Self::new(theme).x_axis
        };
        Self {
            background: None,
            plot_background: None,
            border: None,
            grid: GridStyle {
                zero: None,
                vertical: false,
                horizontal: false,
                ..Self::new(theme).grid
            },
            x_axis: none,
            y_axis: none,
            margin: Margin::uniform(1.0),
            crosshair: None,
            readout: None,
            legend: None,
            ..Self::new(theme)
        }
    }

    /// The colour series `index` gets when it does not choose one.
    pub fn palette_color(&self, index: usize) -> Color {
        self.palette[index % self.palette.len()]
    }
}

/// Shows a [`Graph`].
///
/// ```rust,no_run
/// # use aurea::ui::{GraphView, Ui};
/// # use aurea::ui::graph::quick;
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let (mut load, cpu) = quick::live("cpu", 600);
/// load.push(cpu, 0.42);
/// let at = aurea::Rect::new(0.0, 0.0, 400.0, 200.0);
/// GraphView::new(&mut load).show(ui, 1, at)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct GraphView<'g> {
    graph: &'g mut Graph,
    style: Option<GraphStyle>,
    readout: Option<&'g str>,
    bare: bool,
    enabled: bool,
}

impl<'g> GraphView<'g> {
    /// Creates a view of `graph`.
    pub fn new(graph: &'g mut Graph) -> Self {
        Self {
            graph,
            style: None,
            readout: None,
            bare: false,
            enabled: true,
        }
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: GraphStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Writes `text` for the value under the pointer, in place of the axes' own numbers.
    /// [`Graph::value_at`] and [`Graph::nearest_point`] tell what is there.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{GraphView, Ui, graph::Graph};
    /// # fn f(ui: &mut Ui<'_, u8>, graph: &mut Graph) -> aurea::AureaResult<()> {
    /// # let at = aurea::Rect::new(0.0, 0.0, 400.0, 200.0);
    /// let value = ui.pointer().and_then(|at| graph.value_at(at));
    /// let (x, y) = value.unwrap_or_default();
    /// let text = format!("{:02}:{:02}, {y:.1} ms", x as u32 / 60, x as u32 % 60);
    /// GraphView::new(graph).readout(&text).show(ui, 1, at)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn readout(mut self, text: &'g str) -> Self {
        self.readout = Some(text);
        self
    }

    /// [`GraphStyle::bare`], and no input: a sparkline.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self.enabled = false;
        self
    }

    /// Whether it takes input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Draws the graph in `rect`.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        Widget::show(self, ui, id, rect)
    }

    fn style_for(&self, theme: &Theme) -> GraphStyle {
        self.style.unwrap_or_else(|| {
            if self.bare {
                GraphStyle::bare(theme)
            } else {
                GraphStyle::new(theme)
            }
        })
    }
}

impl<Id: WidgetId> Widget<Id> for GraphView<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let style = self.style_for(ui.theme);
        let graph = self.graph;
        let row = legend_row(ui, &style, graph, rect);
        let area = plot_area(ui, &style, graph, rect, row);
        graph.resolve(area);
        let input = ui.interact(id, 0, area, Sense::Adjust, self.enabled);
        let mut response = Response::new(rect, input);
        if self.enabled && graph.view.follow(ui, id, input, graph.mappings()) {
            response.changed = true;
            ui.mark_changed();
            graph.resolve(area);
        }
        if input.hovered && self.enabled {
            ui.set_cursor(CursorIcon::Crosshair);
        }
        if input.hovered && (style.crosshair.is_some() || style.readout.is_some()) {
            ui.track_pointer(id, 0);
        }
        let state = ui.eased(id, 0, input);

        if let Some(color) = style.background {
            ui.round(rect, style.radius, color)?;
        }
        if area.width <= 0.0 || area.height <= 0.0 {
            return Ok(response);
        }
        if let Some(color) = style.plot_background {
            ui.fill(area, color)?;
        }
        let maps = graph.mappings();
        let ticks = (graph.x.resolved_ticks(), graph.y.resolved_ticks());
        GridLines {
            x: ticks.0,
            y: ticks.1,
            maps,
            style: style.grid,
        }
        .paint(ui, area)?;
        ui.clipped(area, |ui| traces(ui, graph, &style, area))?;
        cursors(ui, graph, &style, area)?;
        if input.hovered {
            crosshair(ui, graph, &style, area, self.readout)?;
        }
        legend(ui, graph, &style, row.unwrap_or(area))?;
        axes(ui, graph, &style, area)?;
        if let Some(border) = style.border {
            ui.border(area, 0.0, border.width, border.color)?;
        }
        FocusRing::new(ui.theme, style.radius, state.focus).paint(ui, rect)?;
        Ok(response)
    }
}

fn traces<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &mut Graph,
    style: &GraphStyle,
    area: Rect,
) -> AureaResult<()> {
    let maps = graph.mappings();
    let Graph {
        series, projection, ..
    } = graph;
    for (index, series) in series.iter().enumerate() {
        if !series.visible || series.points.is_empty() {
            continue;
        }
        projection.project(
            series.points.iter(),
            series.points.len(),
            (series.plot, series.point_radius),
            maps,
            area,
        );
        let color = series.color.unwrap_or_else(|| style.palette_color(index));
        let base = maps
            .1
            .place(series.baseline)
            .pixel()
            .unwrap_or(area.bottom());
        for points in projection.runs() {
            Trace {
                points,
                envelope: projection.is_envelope(),
                plot: series.plot,
                color,
                width: series.width,
                marks: series.show_points.then_some(series.point_radius),
                base,
                fill_alpha: series.fill_alpha,
            }
            .paint(ui, area)?;
        }
    }
    Ok(())
}

fn cursors<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &Graph,
    style: &GraphStyle,
    area: Rect,
) -> AureaResult<()> {
    let (x_map, y_map) = graph.mappings();
    for cursor in &graph.cursors {
        let map = if cursor.vertical { x_map } else { y_map };
        if let Placed::At(at) = map.place(cursor.value) {
            Marker {
                at,
                vertical: cursor.vertical,
                stroke: Stroke::new(cursor.color.unwrap_or(style.marker), 1.0),
                label: &cursor.label,
            }
            .paint(ui, area)?;
        }
    }
    Ok(())
}

fn crosshair<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &Graph,
    style: &GraphStyle,
    area: Rect,
    readout: Option<&str>,
) -> AureaResult<()> {
    let (Some(at), Some((x, y))) = (ui.pointer(), graph.view.hovered()) else {
        return Ok(());
    };
    if let Some(stroke) = style.crosshair {
        for (at, vertical) in [(at.x, true), (at.y, false)] {
            Marker {
                at,
                vertical,
                stroke,
                label: "",
            }
            .paint(ui, area)?;
        }
    }
    let Some(color) = style.readout else {
        return Ok(());
    };
    let text = readout.map_or_else(|| readout_label(graph, at, (x, y)).into(), Cow::Borrowed);
    let fonts = ui.fonts();
    let line = Rect::new(
        area.x,
        area.y + 2.0,
        area.width - 6.0,
        fonts.small.size * 1.4,
    );
    ui.text(&text, line, &fonts.small, color, Align::End)
}

/// The strip in `rect` of a legend under the plot.
fn legend_row<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    style: &GraphStyle,
    graph: &Graph,
    rect: Rect,
) -> Option<Rect> {
    let text = style.legend?;
    if graph.legend != LegendPlacement::Below {
        return None;
    }
    let entries = legend_entries(graph, style);
    let inside = style.margin.inside(rect);
    let legend = Legend::new(&entries, graph.legend, text);
    let height = legend.height(ui, inside.width);
    (height > 0.0).then(|| Rect::new(inside.x, rect.bottom() - height, inside.width, height))
}

/// The plotting area in `rect`: the margins, a line more on the side of each axis that has a
/// title, for the title to sit in, and the `legend` under the plot.
fn plot_area<Id: WidgetId>(
    ui: &Ui<'_, Id>,
    style: &GraphStyle,
    graph: &Graph,
    rect: Rect,
    legend: Option<Rect>,
) -> Rect {
    let line = line_pitch(&ui.fonts().small);
    let mut margin = style.margin;
    margin.bottom += legend.map_or(0.0, |row| row.height);
    if titled(style.x_axis, &graph.x) {
        margin.bottom += line;
    }
    if titled(style.y_axis, &graph.y) {
        margin.top += line;
    }
    margin.inside(rect)
}

/// Whether an axis draws its title: its style has a label colour and the axis has a label.
fn titled(style: AxisStyle, axis: &Axis) -> bool {
    style.label.is_some() && !axis.label.is_empty()
}

fn axes<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &Graph,
    style: &GraphStyle,
    area: Rect,
) -> AureaResult<()> {
    let (x_map, y_map) = graph.mappings();
    for (ticks, map, side, axis) in [
        (
            graph.x.resolved_ticks(),
            x_map,
            AxisSide::Bottom,
            style.x_axis,
        ),
        (
            graph.y.resolved_ticks(),
            y_map,
            AxisSide::Left,
            style.y_axis,
        ),
    ] {
        AxisMarks {
            ticks,
            map,
            side,
            style: axis,
        }
        .paint(ui, area)?;
    }
    titles(ui, graph, style, area)
}

/// The axis titles: the x title centred under the tick labels, the y title above the axis.
fn titles<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &Graph,
    style: &GraphStyle,
    area: Rect,
) -> AureaResult<()> {
    let line = line_pitch(&ui.fonts().small);
    if let Some(color) = style
        .x_axis
        .label
        .filter(|_| titled(style.x_axis, &graph.x))
    {
        let gap = style.x_axis.tick_length + style.x_axis.label_gap;
        let at = Rect::new(area.x, area.bottom() + gap + line, area.width, line);
        Label::new(&graph.x.label, color)
            .small()
            .centered()
            .paint(ui, at)?;
    }
    if let Some(color) = style
        .y_axis
        .label
        .filter(|_| titled(style.y_axis, &graph.y))
    {
        let at = Rect::new(area.x, area.y - line, area.width, line);
        Label::new(&graph.y.label, color).small().paint(ui, at)?;
    }
    Ok(())
}

/// What the legend lists: the named series, and under the plot the labelled cursors.
fn legend_entries<'g>(graph: &'g Graph, style: &GraphStyle) -> Vec<LegendEntry<'g>> {
    let named = graph.series.iter().enumerate();
    let series = named
        .filter(|(_, s)| s.visible && !s.name.is_empty())
        .map(|(index, s)| {
            let color = s.color.unwrap_or_else(|| style.palette_color(index));
            LegendEntry::new(&s.name, color)
        });
    let has_cursors = graph.legend == LegendPlacement::Below;
    let cursors = graph.cursors.iter();
    let cursors = cursors
        .filter(|cursor| has_cursors && !cursor.label.is_empty())
        .map(|cursor| LegendEntry::new(&cursor.label, cursor.color.unwrap_or(style.marker)));
    series.chain(cursors).collect()
}

/// The legend, in the place the graph asks for.
fn legend<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &Graph,
    style: &GraphStyle,
    area: Rect,
) -> AureaResult<()> {
    let Some(text) = style.legend else {
        return Ok(());
    };
    let entries = legend_entries(graph, style);
    Legend {
        entries: &entries,
        corner: graph.legend,
        text,
        background: style
            .plot_background
            .filter(|_| graph.legend != LegendPlacement::Below),
        clear_readout: style.readout.is_some(),
    }
    .paint(ui, area)
}

/// How near, in pixels, a named series' point must be for the readout to name it.
const SNAP: f32 = 24.0;

/// The readout under the pointer: the nearest named point's series and values, or else the
/// pointer's values.
fn readout_label(graph: &Graph, at: Point, hovered: (f64, f64)) -> String {
    let (x, y) = (&graph.x, &graph.y);
    match graph.nearest_point(at, SNAP) {
        Some(near) => {
            let (px, py) = (readout(near.x, x), readout(near.y, y));
            format!("{}: {px}, {py}", near.series)
        }
        None => format!("{}, {}", readout(hovered.0, x), readout(hovered.1, y)),
    }
}

fn readout(value: f64, axis: &Axis) -> String {
    let span = axis.range().span().abs();
    let decimals = if span > 0.0 && span.is_finite() {
        (3.0 - span.log10().floor()).clamp(0.0, 9.0)
    } else {
        2.0
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let decimals = decimals as usize;
    axis.ticks.readout(value, decimals, axis.readout_decimals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{Axis, Series};
    use crate::ui::rig::{Rig, mouse_move};
    use crate::window::{Modifiers, MouseButton, PointerKind, WindowEvent};

    const W: u32 = 240;
    const H: u32 = 160;
    const FRAME: Rect = Rect::new(0.0, 0.0, W as f32, H as f32);

    fn snap(rig: &Rig) -> Vec<u32> {
        rig.raster.pixels().to_vec()
    }

    fn paint(rig: &mut Rig, graph: &mut Graph, style: Option<GraphStyle>) -> Vec<u32> {
        rig.frame(|ui| {
            let mut view = GraphView::new(graph);
            if let Some(style) = style {
                view = view.style(style);
            }
            view.show(ui, 0, FRAME).expect("draw");
        });
        snap(rig)
    }

    fn px(buf: &[u32], x: u32, y: u32) -> u32 {
        buf[(y * W + x) as usize]
    }

    fn line(count: usize) -> Graph {
        let mut graph = Graph::new();
        graph.add_series(Series::xy(
            "s",
            (0..count)
                .map(|i| {
                    let t = i as f64 / count as f64;
                    (t * 100.0, (t * 12.0).sin())
                })
                .collect(),
        ));
        graph
    }

    #[test]
    fn a_graph_smaller_than_its_margins_draws_its_background() {
        let mut rig = Rig::new((W, H)).still();
        let mut graph = line(10);
        rig.frame(|ui| {
            GraphView::new(&mut graph)
                .show(ui, 0, Rect::new(0.0, 0.0, 20.0, 20.0))
                .expect("draw");
        });
        let buf = snap(&rig);
        assert_ne!(px(&buf, 10, 10) >> 24, 0);
    }

    #[test]
    fn the_wheel_zooms_where_the_pointer_is_and_a_double_click_resets() {
        let mut rig = Rig::new((W, H)).still();
        let mut graph = Graph::new()
            .x(Axis::fixed(0.0, 100.0))
            .y(Axis::fixed(0.0, 1.0));
        paint(&mut rig, &mut graph, None);
        let area = graph.plot_area();
        let (x, y) = (area.x + area.width / 4.0, area.y + area.height / 2.0);
        rig.wheel(x, y, 0.0, 2.0);
        paint(&mut rig, &mut graph, None);
        let zoomed = graph.x.range();
        assert!(zoomed.span() < 100.0, "zoomed in: {zoomed:?}");
        assert!(zoomed.contains(25.0), "around the pointer: {zoomed:?}");
        assert_eq!(graph.y.range(), Range::new(0.0, 1.0), "y left alone");
        for _ in 0..2 {
            rig.send(WindowEvent::MouseButton {
                button: MouseButton::Left,
                pressed: true,
                modifiers: Modifiers::default(),
                x: f64::from(x),
                y: f64::from(y),
                click_count: 2,
                time: Default::default(),
                pointer: PointerKind::Mouse,
            });
        }
        paint(&mut rig, &mut graph, None);
        assert_eq!(graph.x.range(), Range::new(0.0, 100.0), "reset");
    }

    #[test]
    fn the_readout_follows_the_pointer_across_the_plot() {
        let mut rig = Rig::new((W, H)).still();
        let mut graph = line(50);
        let style = GraphStyle::new(&rig.theme);
        paint(&mut rig, &mut graph, Some(style));
        let plot = graph.plot_area();
        let y = plot.y + plot.height / 2.0;
        assert!(
            rig.send(mouse_move(plot.x + 10.0, y, 0)),
            "entering the plot"
        );
        paint(&mut rig, &mut graph, Some(style));
        let entered = graph.view.hovered();
        assert!(
            rig.send(mouse_move(plot.x + 60.0, y, 0)),
            "a move inside the plot asks for a frame"
        );
        paint(&mut rig, &mut graph, Some(style));
        assert_ne!(
            graph.view.hovered(),
            entered,
            "the readout follows the pointer"
        );
    }

    #[test]
    fn a_plot_with_no_crosshair_or_readout_asks_for_no_frame_inside() {
        let mut rig = Rig::new((W, H)).still();
        let mut graph = line(50);
        let style = GraphStyle {
            crosshair: None,
            readout: None,
            ..GraphStyle::new(&rig.theme)
        };
        paint(&mut rig, &mut graph, Some(style));
        let plot = graph.plot_area();
        let y = plot.y + plot.height / 2.0;
        rig.send(mouse_move(plot.x + 10.0, y, 0));
        paint(&mut rig, &mut graph, Some(style));
        assert!(!rig.send(mouse_move(plot.x + 60.0, y, 0)));
    }
}
