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
pub use plot::{Graph, LegendPlacement};
pub use project::Projection;
pub(crate) use project::bar_width;
pub use scale::{Mapping, Placed, Range, Scale};
pub use scope::{Channel, Scope, Timebase, Trigger, TriggerEdge, TriggerMode};
pub use scope_view::{ScopeStyle, ScopeView};
pub use series::{Plot, PointIter, Points, Series};
pub(crate) use ticks::engineering;
pub use ticks::{Tick, TickPlan};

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
    bare: bool,
    enabled: bool,
}

impl<'g> GraphView<'g> {
    /// Creates a view of `graph`.
    pub fn new(graph: &'g mut Graph) -> Self {
        Self {
            graph,
            style: None,
            bare: false,
            enabled: true,
        }
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: GraphStyle) -> Self {
        self.style = Some(style);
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
        let area = plot_area(ui, &style, graph, rect);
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
            crosshair(ui, graph, &style, area)?;
        }
        legend(ui, graph, &style, area)?;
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
                envelope: projection.envelope(),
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
    let text = readout_label(graph, at, (x, y));
    let fonts = ui.fonts();
    let line = Rect::new(
        area.x,
        area.y + 2.0,
        area.width - 6.0,
        fonts.small.size * 1.4,
    );
    ui.text(&text, line, &fonts.small, color, Align::End)
}

/// The plotting area in `rect`: the margins, and a line more on the side of each axis that has
/// a title, for the title to sit in.
fn plot_area<Id: WidgetId>(ui: &Ui<'_, Id>, style: &GraphStyle, graph: &Graph, rect: Rect) -> Rect {
    let line = line_pitch(&ui.fonts().small);
    let mut margin = style.margin;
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

/// The legend of the named series, in the corner the graph asks for.
fn legend<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    graph: &Graph,
    style: &GraphStyle,
    area: Rect,
) -> AureaResult<()> {
    let Some(text) = style.legend else {
        return Ok(());
    };
    let entries: Vec<LegendEntry> = graph
        .series
        .iter()
        .enumerate()
        .filter(|(_, s)| s.visible && !s.name.is_empty())
        .map(|(index, s)| LegendEntry {
            name: &s.name,
            color: s.color.unwrap_or_else(|| style.palette_color(index)),
        })
        .collect();
    Legend {
        entries: &entries,
        corner: graph.legend,
        text,
        background: style.plot_background,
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
    match graph.nearest_named(at, SNAP) {
        Some((name, px, py)) => format!("{name}: {}, {}", readout(px, x), readout(py, y)),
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
    use super::{Axis, Series, quick};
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

    fn ink(buf: &[u32], ground: u32) -> usize {
        buf.iter().filter(|&&p| p != 0 && p != ground).count()
    }

    fn px(buf: &[u32], x: u32, y: u32) -> u32 {
        buf[(y * W + x) as usize]
    }

    /// Fully covered trace pixels: unnamed, so no legend swatch shares the colour.
    const TRACE: u32 = 0xFFFF_00FF;

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn trace_pixels(buf: &[u32], area: Rect) -> Vec<(u32, u32)> {
        let (x0, y0) = (area.x as u32, area.y as u32);
        let (x1, y1) = (area.right() as u32, area.bottom() as u32);
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| px(buf, x, y) == TRACE)
            .collect()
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

    fn traced(count: usize, y: impl Fn(f64) -> f64) -> Graph {
        let mut graph = Graph::new().y(Axis::fixed(0.0, 1.0));
        let points = (0..count)
            .map(|i| {
                let x = i as f64 / count as f64 * 100.0;
                (x, y(x))
            })
            .collect();
        graph.add_series(
            Series::xy("", points)
                .color(Color::rgb(255, 0, 255))
                .width(3.0),
        );
        graph
    }

    #[test]
    fn a_line_is_drawn_at_every_density() {
        let mut rig = Rig::new(W, H).still();
        let mut blank = Vec::new();
        for count in [2usize, 50, 479, 480, 481, 1000, 100_000] {
            let mut graph = traced(count, |x| (x * 0.12).sin() * 0.4 + 0.5);
            let buf = paint(&mut rig, &mut graph, None);
            if trace_pixels(&buf, graph.plot_area()).len() < 20 {
                blank.push(count);
            }
        }
        assert!(
            blank.is_empty(),
            "traces without their own pixels: {blank:?}"
        );
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn a_windowed_line_draws_its_newest_data() {
        let mut rig = Rig::new(W, H).still();
        for count in [50usize, 5000, 100_000] {
            // the older half sits high and the newest half low
            let mut graph =
                traced(count, |x| if x < 50.0 { 0.9 } else { 0.1 }).x(Axis::window(50.0));
            let buf = paint(&mut rig, &mut graph, None);
            let area = graph.plot_area();
            let pixels = trace_pixels(&buf, area);
            assert!(pixels.len() >= 20, "{count} points left the plot blank");
            let mid = area.y + area.height / 2.0;
            // the step from old to new may still show at the left edge
            let from = area.x + area.width / 10.0;
            assert!(
                pixels
                    .iter()
                    .filter(|&&(x, _)| x as f32 > from)
                    .all(|&(_, y)| y as f32 > mid),
                "{count} points: the visible trace is the old range"
            );
        }
    }

    #[test]
    fn a_bare_graph_leaves_the_frame_alone() {
        let mut rig = Rig::new(W, H).still();
        let mut graph = quick::sparkline(&[0.0, 1.0, 0.5]);
        rig.frame(|ui| {
            GraphView::new(&mut graph)
                .bare()
                .show(ui, 0, FRAME)
                .expect("draw");
        });
        let buf = snap(&rig);
        assert_eq!(px(&buf, 0, 0), 0, "no background in a corner");
        assert!(ink(&buf, 0) > 0, "but the trace is there");
    }

    #[test]
    fn the_trace_is_clipped_to_the_plot_area() {
        let mut rig = Rig::new(W, H).still();
        let style = GraphStyle {
            margin: Margin::new(40.0, 10.0, 10.0, 20.0),
            ..GraphStyle::bare(&rig.theme)
        };
        let mut graph = Graph::new()
            .x(Axis::fixed(0.0, 1.0))
            .y(Axis::fixed(0.0, 1.0));
        graph.add_series(
            Series::xy("", vec![(-50.0, -50.0), (50.0, 50.0)])
                .color(Color::rgb(255, 0, 255))
                .width(3.0),
        );
        let buf = paint(&mut rig, &mut graph, Some(style));
        assert!(
            trace_pixels(&buf, graph.plot_area()).len() >= 20,
            "the part of the trace inside the plot is drawn"
        );
        for y in 0..H {
            for x in 0..38 {
                assert_eq!(px(&buf, x, y), 0, "trace escaped at ({x}, {y})");
            }
        }
    }

    #[test]
    fn a_graph_smaller_than_its_margins_draws_its_background() {
        let mut rig = Rig::new(W, H).still();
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
        let mut rig = Rig::new(W, H).still();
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
    fn a_named_series_gets_a_legend_swatch_unless_the_legend_is_off() {
        let mut rig = Rig::new(W, H).still();
        let mut graph = Graph::new();
        graph.add_series(Series::xy("named", Vec::new()).color(Color::rgb(255, 0, 255)));
        graph.add_series(Series::xy("", Vec::new()).color(Color::rgb(0, 255, 0)));
        let buf = paint(&mut rig, &mut graph, None);
        assert!(buf.contains(&0xFFFF_00FF), "the named series' swatch");
        assert!(!buf.contains(&0xFF00_FF00), "unnamed series skipped");
        let mut off = graph.clone().legend(LegendPlacement::Off);
        let buf = paint(&mut rig, &mut off, None);
        assert!(!buf.contains(&0xFFFF_00FF), "no legend when off");
    }

    #[test]
    fn an_axis_title_takes_a_line_from_the_plot() {
        let mut rig = Rig::new(W, H).still();
        let mut plain = line(10);
        paint(&mut rig, &mut plain, None);
        let mut titled = line(10)
            .x(Axis::auto().label("Time"))
            .y(Axis::auto().label("Level"));
        paint(&mut rig, &mut titled, None);
        assert!(titled.plot_area().bottom() < plain.plot_area().bottom());
        assert!(titled.plot_area().y > plain.plot_area().y);
    }

    #[test]
    fn the_readout_names_the_series_nearest_the_pointer() {
        let mut graph = Graph::new()
            .x(Axis::fixed(0.0, 100.0))
            .y(Axis::fixed(0.0, 100.0));
        graph.add_series(Series::xy("temp", vec![(50.0, 50.0)]));
        graph.resolve(Rect::new(0.0, 0.0, 100.0, 100.0));
        let near = readout_label(&graph, Point::new(51.0, 49.0), (51.0, 51.0));
        assert!(near.starts_with("temp: 50"), "{near}");
        let far = readout_label(&graph, Point::new(90.0, 10.0), (90.0, 90.0));
        assert_eq!(far, "90.0, 90.0");
    }

    #[test]
    fn readouts_keep_the_digits_the_view_needs() {
        assert_eq!(readout(5.123_456, &Axis::fixed(0.0, 10.0)), "5.12");
        assert_eq!(readout(1234.4, &Axis::fixed(0.0, 10_000.0)), "1234");
        assert_eq!(readout(0.000_123_4, &Axis::fixed(0.0, 0.001)), "0.000123");
    }

    #[test]
    fn readouts_take_the_axis_unit_and_fixed_digits() {
        let ms = Axis::fixed(0.0, 100.0).ticks(TickPlan::default().suffix(" ms"));
        assert_eq!(readout(19.873, &ms), "19.9 ms");
        assert_eq!(readout(19.873, &ms.readout_decimals(2)), "19.87 ms");
        let volts = Axis::fixed(0.0, 0.1).ticks(TickPlan::default().engineering(true).suffix("V"));
        assert_eq!(readout(0.0198, &volts), "19.8mV");
    }

    #[test]
    fn the_readout_follows_the_pointer_across_the_plot() {
        let mut rig = Rig::new(W, H).still();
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
        let mut rig = Rig::new(W, H).still();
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
