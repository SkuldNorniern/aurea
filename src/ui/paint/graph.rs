//! The pieces a plot is drawn from: the grid, an axis's ticks and labels, a trace, and a marker
//! line.

use crate::AureaResult;
use crate::render::{Color, Point, Rect};
use crate::ui::frame::{Ui, fill, hard_lines, line_pitch};
use crate::ui::graph::{LegendPlacement, Mapping, Placed, Plot, Tick, bar_width};
use crate::ui::state::WidgetId;

use super::{Component, Label};

/// How a line is drawn.
///
/// ```
/// use aurea::render::Color;
/// use aurea::ui::Stroke;
///
/// let line = Stroke::new(Color::rgb(56, 92, 230), 2.0);
/// assert_eq!(line.width, 2.0);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stroke {
    /// Colour of the line.
    pub color: Color,
    /// Width in pixels.
    pub width: f32,
}

crate::ui::builders::builders!(Stroke {
    color: Color,
    width: f32,
});

impl Stroke {
    /// Creates a stroke of the given colour and width.
    pub const fn new(color: Color, width: f32) -> Self {
        Self { color, width }
    }
}

/// The lines behind a trace.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct GridStyle {
    /// Lines at labelled ticks.
    pub major: Stroke,
    /// Lines at unlabelled ticks.
    pub minor: Stroke,
    /// The line at zero, drawn over the grid.
    pub zero: Option<Stroke>,
    /// Draws lines at the x ticks.
    pub vertical: bool,
    /// Draws lines at the y ticks.
    pub horizontal: bool,
}

crate::ui::builders::builders!(GridStyle {
    major: Stroke,
    minor: Stroke,
    zero: Option<Stroke>,
    vertical: bool,
    horizontal: bool,
});

impl GridStyle {
    /// Both directions drawn with `major` and `minor` lines, and no line at zero.
    pub const fn new(major: Stroke, minor: Stroke) -> Self {
        Self {
            major,
            minor,
            zero: None,
            vertical: true,
            horizontal: true,
        }
    }
}

/// One axis: its line, ticks and labels.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct AxisStyle {
    /// The axis line itself.
    pub line: Option<Stroke>,
    /// Tick marks poking out of the axis.
    pub tick: Option<Stroke>,
    /// How far a major tick sticks out, in pixels.
    pub tick_length: f32,
    /// How far a minor tick sticks out, in pixels.
    pub minor_tick_length: f32,
    /// The labels' colour, in the theme's small font.
    pub label: Option<Color>,
    /// Gap between the ticks and their labels.
    pub label_gap: f32,
}

crate::ui::builders::builders!(AxisStyle {
    line: Option<Stroke>,
    tick: Option<Stroke>,
    tick_length: f32,
    minor_tick_length: f32,
    label: Option<Color>,
    label_gap: f32,
});

impl AxisStyle {
    /// Ticks 4 pixels long (2 for minor ones) and labels 4 pixels off them, with no line, tick or
    /// label colour set.
    pub const fn new() -> Self {
        Self {
            line: None,
            tick: None,
            tick_length: 4.0,
            minor_tick_length: 2.0,
            label: None,
            label_gap: 4.0,
        }
    }
}

impl Default for AxisStyle {
    fn default() -> Self {
        Self::new()
    }
}

/// The grid over a plotting area, at the axes' ticks.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct GridLines<'t> {
    /// X-axis ticks, each a vertical line.
    pub x: &'t [Tick],
    /// Y-axis ticks, each a horizontal line.
    pub y: &'t [Tick],
    /// Mappings from values to pixels, for x and y.
    pub maps: (Mapping, Mapping),
    /// Line styles.
    pub style: GridStyle,
}

impl<'t> GridLines<'t> {
    /// A grid at the `x` and `y` ticks, placed by `maps`.
    pub const fn new(
        x: &'t [Tick],
        y: &'t [Tick],
        maps: (Mapping, Mapping),
        style: GridStyle,
    ) -> Self {
        Self { x, y, maps, style }
    }
}

impl Component for GridLines<'_> {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        let s = self.style;
        let (x_map, y_map) = self.maps;
        if s.vertical {
            self.lines(ui, self.x, x_map, true, area)?;
        }
        if s.horizontal {
            self.lines(ui, self.y, y_map, false, area)?;
        }
        let Some(zero) = s.zero else {
            return Ok(());
        };
        if let Placed::At(py) = y_map.place(0.0) {
            hline(ui, py, area.x, area.right(), zero)?;
        }
        if let Placed::At(px) = x_map.place(0.0) {
            vline(ui, px, area.y, area.bottom(), zero)?;
        }
        Ok(())
    }
}

impl GridLines<'_> {
    fn lines<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        ticks: &[Tick],
        map: Mapping,
        vertical: bool,
        area: Rect,
    ) -> AureaResult<()> {
        for tick in ticks {
            let Placed::At(at) = map.place(tick.value) else {
                continue;
            };
            let line = if tick.major {
                self.style.major
            } else {
                self.style.minor
            };
            if vertical {
                vline(ui, at, area.y, area.bottom(), line)?;
            } else {
                hline(ui, at, area.x, area.right(), line)?;
            }
        }
        Ok(())
    }
}

/// Which side of the plotting area an axis runs along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisSide {
    /// The x axis, labels centred under their ticks.
    Bottom,
    /// The y axis, labels right-aligned against their ticks.
    Left,
}

/// An axis line, its ticks and their labels, along one side of a plotting area.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct AxisMarks<'t> {
    /// Ticks to mark and label.
    pub ticks: &'t [Tick],
    /// Maps tick values to pixels.
    pub map: Mapping,
    /// Side of the plotting area the axis runs along.
    pub side: AxisSide,
    /// Line, tick and label styles.
    pub style: AxisStyle,
}

impl<'t> AxisMarks<'t> {
    /// Marks for `ticks` along `side`, placed by `map`.
    pub const fn new(ticks: &'t [Tick], map: Mapping, side: AxisSide, style: AxisStyle) -> Self {
        Self {
            ticks,
            map,
            side,
            style,
        }
    }
}

impl Component for AxisMarks<'_> {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        let s = self.style;
        if let Some(line) = s.line {
            match self.side {
                AxisSide::Bottom => hline(ui, area.bottom(), area.x, area.right(), line)?,
                AxisSide::Left => vline(ui, area.x, area.y, area.bottom(), line)?,
            }
        }
        let fonts = ui.fonts();
        for tick in self.ticks {
            let Placed::At(at) = self.map.place(tick.value) else {
                continue;
            };
            let length = if tick.major {
                s.tick_length
            } else {
                s.minor_tick_length
            };
            if let Some(mark) = s.tick {
                match self.side {
                    AxisSide::Bottom => vline(ui, at, area.bottom(), area.bottom() + length, mark)?,
                    AxisSide::Left => hline(ui, at, area.x - length, area.x, mark)?,
                }
            }
            let Some(color) = s.label.filter(|_| tick.major && !tick.label.is_empty()) else {
                continue;
            };
            let m = ui.measure(&tick.label, &fonts.small);
            let gap = length + s.label_gap;
            let origin = match self.side {
                AxisSide::Bottom => Point::new(at - m.width / 2.0, area.bottom() + gap + m.ascent),
                AxisSide::Left => Point::new(area.x - gap - m.width, at + m.ascent / 2.0),
            };
            ui.ctx
                .draw_text_with_font(&tick.label, origin, &fonts.small, &fill(color))?;
        }
        Ok(())
    }
}

/// One series, already projected to the screen.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Trace<'p> {
    /// Points in pixels.
    pub points: &'p [Point],
    /// The points are per-column spans rather than the trace itself.
    pub envelope: bool,
    /// How the points are drawn.
    pub plot: Plot,
    /// Colour of the trace.
    pub color: Color,
    /// Line width in pixels.
    pub width: f32,
    /// A mark at every point too, this big.
    pub marks: Option<f32>,
    /// Where an area or bars fill down to, in pixels.
    pub base: f32,
    /// An area's fill opacity, 0 to 1.
    pub fill_alpha: f32,
}

impl<'p> Trace<'p> {
    /// `points` drawn as `plot` in `color`: 1 pixel wide, no marks, filling down to 0.
    pub const fn new(points: &'p [Point], plot: Plot, color: Color) -> Self {
        Self {
            points,
            envelope: false,
            plot,
            color,
            width: 1.0,
            marks: None,
            base: 0.0,
            fill_alpha: 0.25,
        }
    }
}

crate::ui::builders::builders!(Trace<'p> {
    envelope: bool,
    width: f32,
    marks: Option<f32>,
    base: f32,
    fill_alpha: f32,
});

impl Component for Trace<'_> {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, _area: Rect) -> AureaResult<()> {
        let points = self.points;
        if points.is_empty() {
            return Ok(());
        }
        if self.envelope {
            return self.spans(ui);
        }
        match self.plot {
            Plot::Line => ui.polyline(points, self.width, self.color)?,
            Plot::Step => ui.stroke_through(steps(points), self.width, self.color)?,
            Plot::Points => {}
            Plot::Area => {
                let (first, last) = (points[0], points[points.len() - 1]);
                let outline = [Point::new(first.x, self.base)]
                    .into_iter()
                    .chain(points.iter().copied())
                    .chain([Point::new(last.x, self.base)]);
                ui.fill_through(outline, self.color.fade(self.fill_alpha))?;
                ui.polyline(points, self.width, self.color)?;
            }
            Plot::Bars => self.bars(ui)?,
        }
        let radius = match self.plot {
            Plot::Points => Some(self.marks.unwrap_or(2.0)),
            _ => self.marks,
        };
        if let Some(radius) = radius {
            for point in points {
                ui.circle(*point, radius, self.color)?;
            }
        }
        Ok(())
    }
}

impl Trace<'_> {
    fn spans<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let thickness = self.width.max(1.0);
        let points = self.points;
        let mut i = 0;
        while i < points.len() {
            let first = points[i];
            let second = points
                .get(i + 1)
                .filter(|next| (next.x - first.x).abs() < 0.5);
            let (top, bottom) = second.map_or((first.y, first.y), |next| {
                (first.y.min(next.y), first.y.max(next.y))
            });
            let height = (bottom - top).max(thickness);
            ui.fill(Rect::new(first.x, top, thickness, height), self.color)?;
            i += if second.is_some() { 2 } else { 1 };
        }
        Ok(())
    }

    fn bars<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let width = bar_width(self.points);
        for point in self.points {
            let height = (point.y - self.base).abs();
            if height > 0.0 {
                let top = point.y.min(self.base);
                ui.fill(
                    Rect::new(point.x - width / 2.0, top, width, height),
                    self.color,
                )?;
            }
        }
        Ok(())
    }
}

fn steps(points: &[Point]) -> impl Iterator<Item = Point> + '_ {
    let corners = points
        .windows(2)
        .flat_map(|pair| [Point::new(pair[1].x, pair[0].y), pair[1]]);
    points.first().copied().into_iter().chain(corners)
}

/// A line across a plotting area at one place, with a label by it.
///
/// ```rust,no_run
/// # use aurea::render::Color;
/// # use aurea::ui::{Component, Marker, Stroke, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let stroke = Stroke::new(Color::rgb(240, 190, 90), 1.0);
/// let limit = Marker::new(120.0, stroke).label("limit");
/// limit.paint(ui, aurea::Rect::new(0.0, 0.0, 300.0, 200.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Marker<'l> {
    /// The pixel it sits at: x for a vertical marker, y for a horizontal.
    pub at: f32,
    /// Whether the line is vertical.
    pub vertical: bool,
    /// Line colour and width.
    pub stroke: Stroke,
    /// Written beside it in the small font.
    pub label: &'l str,
}

impl<'l> Marker<'l> {
    /// A horizontal marker at pixel `at` with no label.
    pub const fn new(at: f32, stroke: Stroke) -> Self {
        Self {
            at,
            vertical: false,
            stroke,
            label: "",
        }
    }
}

crate::ui::builders::builders!(Marker<'l> {
    at: f32,
    vertical: bool,
    stroke: Stroke,
    label: &'l str,
});

impl Component for Marker<'_> {
    #[allow(clippy::cast_precision_loss)]
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        let origin = if self.vertical {
            vline(ui, self.at, area.y, area.bottom(), self.stroke)?;
            Point::new(self.at + 3.0, area.y + 12.0)
        } else {
            hline(ui, self.at, area.x, area.right(), self.stroke)?;
            Point::new(area.x + 3.0, self.at - 3.0)
        };
        if self.label.is_empty() {
            return Ok(());
        }
        let fonts = ui.fonts();
        let pitch = line_pitch(&fonts.small);
        let ink = fill(self.stroke.color);
        for (i, line) in hard_lines(self.label).enumerate() {
            let at = Point::new(origin.x, origin.y + pitch * i as f32);
            ui.ctx.draw_text_with_font(&line, at, &fonts.small, &ink)?;
        }
        Ok(())
    }
}

/// One series in a legend: a swatch and its name.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct LegendEntry<'t> {
    /// Written beside the swatch.
    pub name: &'t str,
    /// Colour of the swatch.
    pub color: Color,
}

impl<'t> LegendEntry<'t> {
    /// A row named `name` with a `color` swatch.
    pub const fn new(name: &'t str, color: Color) -> Self {
        Self { name, color }
    }
}

const SWATCH: f32 = 8.0;
const LEGEND_PAD: f32 = 6.0;
const LEGEND_EDGE: f32 = 6.0;
/// Between a swatch and its name.
const LEGEND_GAP: f32 = 6.0;
/// Between two entries side by side.
const LEGEND_BETWEEN: f32 = 14.0;

/// The names of the series in a plotting area, one row each, in a corner of it. With
/// [`LegendPlacement::Below`] they go side by side from the area's top left, and wrap.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Legend<'t> {
    /// The rows, top to bottom.
    pub entries: &'t [LegendEntry<'t>],
    /// Which corner, or `Below` for rows; [`LegendPlacement::Off`] draws nothing.
    pub corner: LegendPlacement,
    /// Text colour.
    pub text: Color,
    /// Behind the rows, if any.
    pub background: Option<Color>,
    /// Whether a top corner clears a readout line above it.
    pub clear_readout: bool,
}

impl<'t> Legend<'t> {
    /// `entries` in `corner`, written in `text`, with nothing behind them.
    pub const fn new(entries: &'t [LegendEntry<'t>], corner: LegendPlacement, text: Color) -> Self {
        Self {
            entries,
            corner,
            text,
            background: None,
            clear_readout: false,
        }
    }

    /// How tall its rows are in an area `width` wide, with [`LegendPlacement::Below`].
    pub fn height<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, width: f32) -> f32 {
        let pitch = line_pitch(&ui.fonts().small);
        let last = self.flow(ui, Rect::new(0.0, 0.0, width, 0.0)).pop();
        last.map_or(0.0, |at| at.y + pitch + LEGEND_PAD)
    }

    /// Where each entry goes, side by side in rows from the top left of `area`.
    fn flow<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, area: Rect) -> Vec<Rect> {
        let fonts = ui.fonts();
        let pitch = line_pitch(&fonts.small);
        let (mut x, mut y) = (area.x, area.y + LEGEND_PAD);
        let mut places = Vec::with_capacity(self.entries.len());
        for entry in self.entries {
            let full = SWATCH + LEGEND_GAP + ui.text_width(entry.name, &fonts.small);
            let width = full.min(area.width).max(0.0);
            if x > area.x && x + width > area.right() {
                (x, y) = (area.x, y + pitch);
            }
            places.push(Rect::new(x, y, width, pitch));
            x += width + LEGEND_BETWEEN;
        }
        places
    }

    /// The swatch and the name of `entry` in `at`.
    fn paint_entry<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        entry: &LegendEntry<'_>,
        at: Rect,
    ) -> AureaResult<()> {
        let (swatch, name) = at.split_left(SWATCH, LEGEND_GAP);
        ui.fill(swatch.centered(SWATCH, SWATCH), entry.color)?;
        Label::new(entry.name, self.text).small().paint(ui, name)
    }

    /// The rows in `area`, on a background if it has one.
    fn paint_rows<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        if let Some(background) = self.background {
            ui.round(area, 4.0, background.fade(0.85))?;
        }
        let places = self.flow(ui, area);
        for (entry, at) in self.entries.iter().zip(places) {
            self.paint_entry(ui, entry, at)?;
        }
        Ok(())
    }
}

crate::ui::builders::builders!(Legend<'t> {
    background: Option<Color>,
    clear_readout: bool,
});

impl Component for Legend<'_> {
    #[allow(clippy::cast_precision_loss)]
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        if self.entries.is_empty() || self.corner == LegendPlacement::Off {
            return Ok(());
        }
        if self.corner == LegendPlacement::Below {
            return self.paint_rows(ui, area);
        }
        let fonts = ui.fonts();
        let small = &fonts.small;
        let pitch = line_pitch(small);
        let mut names = 0.0_f32;
        for entry in self.entries {
            names = names.max(ui.text_width(entry.name, small));
        }
        let width = SWATCH + LEGEND_GAP + names + LEGEND_PAD * 2.0;
        let height = pitch * self.entries.len() as f32 + LEGEND_PAD * 2.0;
        let top = if self.clear_readout {
            small.size * 1.4 + 4.0
        } else {
            LEGEND_EDGE
        };
        let (left, right) = (area.x + LEGEND_EDGE, area.right() - LEGEND_EDGE - width);
        let (above, below) = (area.y + top, area.bottom() - LEGEND_EDGE - height);
        let (x, y) = match self.corner {
            LegendPlacement::TopLeft => (left, above),
            LegendPlacement::BottomLeft => (left, below),
            LegendPlacement::BottomRight => (right, below),
            LegendPlacement::Off | LegendPlacement::Below | LegendPlacement::TopRight => {
                (right, above)
            }
        };
        let rect = Rect::new(x, y, width, height);
        if let Some(background) = self.background {
            ui.round(rect, 4.0, background.fade(0.85))?;
        }
        for (row, entry) in self.entries.iter().enumerate() {
            let row_top = rect.y + LEGEND_PAD + pitch * row as f32;
            let inner = width - LEGEND_PAD * 2.0;
            let at = Rect::new(rect.x + LEGEND_PAD, row_top, inner, pitch);
            self.paint_entry(ui, entry, at)?;
        }
        Ok(())
    }
}

fn hline<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    y: f32,
    x0: f32,
    x1: f32,
    s: Stroke,
) -> AureaResult<()> {
    ui.line(Point::new(x0, y), Point::new(x1, y), s.width, s.color)
}

fn vline<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    x: f32,
    y0: f32,
    y1: f32,
    s: Stroke,
) -> AureaResult<()> {
    ui.line(Point::new(x, y0), Point::new(x, y1), s.width, s.color)
}
