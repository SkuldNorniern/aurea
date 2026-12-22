//! The smallest pieces: things that only draw.

#[cfg(feature = "ui-color")]
mod color;
mod decor;
mod editor;
#[cfg(feature = "ui-graph")]
mod graph;
mod panel;

#[cfg(feature = "ui-color")]
pub use color::{AlphaStrip, Checker, HueStrip, PickRing, SvField};
pub use decor::{Badge, BadgeTone, Separator, Spinner};
pub use editor::{DetailRow, PromptLine};
#[cfg(feature = "ui-graph")]
pub use graph::{
    AxisMarks, AxisSide, AxisStyle, GridLines, GridStyle, Legend, LegendEntry, Marker, Stroke,
    Trace,
};
pub use panel::Panel;

use std::fmt::{self, Write};
use std::mem;

use crate::AureaResult;
use crate::render::{Color, Font, Icon, Image, Point, Rect, VectorImage};
use crate::ui::frame::{Align, Ui, hard_lines, line_pitch};
use crate::ui::state::WidgetId;

/// Something that draws itself into a rect.
pub trait Component {
    /// Draws the component into `rect`.
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()>;
}

/// A soft shadow under a surface: the same shape, offset, grown and blurred.
///
/// ```
/// use aurea::render::Color;
/// use aurea::ui::Shadow;
///
/// let shadow = Shadow::new(Color::rgba(0, 0, 0, 70)).offset(0.0, 8.0).blur(18.0);
/// assert_eq!((shadow.dx, shadow.dy, shadow.blur), (0.0, 8.0, 18.0));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "it does nothing until given to what draws it"]
pub struct Shadow {
    /// Shadow colour.
    pub color: Color,
    /// Horizontal offset.
    pub dx: f32,
    /// Vertical offset.
    pub dy: f32,
    /// How much bigger than the surface on each side.
    pub grow: f32,
    /// Blur radius in logical pixels, as in CSS; 0 is a hard edge.
    pub blur: f32,
}

impl Shadow {
    /// One pixel down, with a 3 pixel blur.
    pub const fn new(color: Color) -> Self {
        Self {
            color,
            dx: 0.0,
            dy: 1.0,
            grow: 0.0,
            blur: 3.0,
        }
    }

    /// Sets the blur radius.
    pub const fn blur(mut self, blur: f32) -> Self {
        self.blur = blur;
        self
    }

    /// Sets the offset.
    pub const fn offset(mut self, dx: f32, dy: f32) -> Self {
        self.dx = dx;
        self.dy = dy;
        self
    }

    /// Sets how much bigger than the surface it is.
    pub const fn grow(mut self, grow: f32) -> Self {
        self.grow = grow;
        self
    }
}

/// A line just inside a surface's edge.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Border {
    /// Border line width.
    pub width: f32,
    /// Border colour.
    pub color: Color,
}

impl Border {
    /// A `width` wide line of `color`.
    pub const fn new(width: f32, color: Color) -> Self {
        Self { width, color }
    }
}

/// A rounded box: shadow, fill and border, drawn in that order.
///
/// ```rust,no_run
/// # use aurea::render::Color;
/// # use aurea::ui::{Component, Shadow, Surface, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let card = Surface::new(Color::rgb(24, 27, 33))
///     .radius(8.0)
///     .border(1.0, Color::rgb(52, 57, 68))
///     .shadow(Shadow::new(Color::rgba(0, 0, 0, 110)).blur(12.0));
/// card.paint(ui, aurea::Rect::new(20.0, 20.0, 200.0, 120.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Surface {
    /// Fill colour.
    pub fill: Color,
    /// Corner radius; half the shorter side or more makes a pill.
    pub radius: f32,
    /// Border, if any.
    pub border: Option<Border>,
    /// Shadow, if any.
    pub shadow: Option<Shadow>,
}

impl Surface {
    /// A surface of `fill` with square corners and no border or shadow.
    pub const fn new(fill: Color) -> Self {
        Self {
            fill,
            radius: 0.0,
            border: None,
            shadow: None,
        }
    }

    /// Sets the corner radius.
    pub const fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// A pill: the radius is clamped to half the shorter side when drawn.
    pub const fn pill(self) -> Self {
        self.radius(f32::MAX)
    }

    /// Adds a border `width` wide in `color`.
    pub const fn border(mut self, width: f32, color: Color) -> Self {
        self.border = Some(Border { width, color });
        self
    }

    /// Adds a shadow.
    pub const fn shadow(mut self, shadow: Shadow) -> Self {
        self.shadow = Some(shadow);
        self
    }

    /// Everything faded by `alpha`, for a disabled or appearing surface.
    pub fn fade(mut self, alpha: f32) -> Self {
        self.fill = self.fill.fade(alpha);
        if let Some(border) = &mut self.border {
            border.color = border.color.fade(alpha);
        }
        if let Some(shadow) = &mut self.shadow {
            shadow.color = shadow.color.fade(alpha);
        }
        self
    }
}

impl Component for Surface {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let radius = self.radius.min(rect.width / 2.0).min(rect.height / 2.0);
        if let Some(s) = self.shadow {
            let under = Rect::new(rect.x + s.dx, rect.y + s.dy, rect.width, rect.height);
            ui.shadow(under.inset(-s.grow), radius + s.grow, s.blur, s.color)?;
        }
        ui.round(rect, radius, self.fill)?;
        match self.border {
            Some(b) => ui.border(rect, radius, b.width, b.color),
            None => Ok(()),
        }
    }
}

/// Which of the theme's fonts a label uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextSize {
    /// Body size, the default.
    #[default]
    Body,
    /// Body size, bold: button labels and headings.
    Strong,
    /// Values, hints and tooltips.
    Small,
}

/// What a label does with text wider than its rect.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Overflow {
    /// Cut short with an ellipsis: the lines that fit the rect's height, the first always, and
    /// the last one shown ends with an ellipsis when lines are left out.
    #[default]
    Ellipsis,
    /// Wrapped at spaces and after a hyphen or slash, lines this far apart, from the top of the
    /// rect. A word wider than the rect is broken between characters, and only the whole lines
    /// that fit are drawn.
    Wrap(f32),
    /// Drawn past the rect.
    Visible,
}

/// A line of text, or a wrapped paragraph.
///
/// ```rust,no_run
/// # use aurea::render::Color;
/// # use aurea::ui::{Component, Label, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let title = Label::new("Settings", Color::rgb(226, 230, 236)).strong().centered();
/// title.paint(ui, aurea::Rect::new(20.0, 20.0, 200.0, 28.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Label<'t> {
    /// The text to draw.
    pub text: &'t str,
    /// Text colour.
    pub color: Color,
    /// Which theme font to use.
    pub size: TextSize,
    /// A font of the app's own instead of one of the theme's.
    pub font: Option<&'t Font>,
    /// Alignment within the rect.
    pub align: Align,
    /// What happens to text wider than the rect.
    pub overflow: Overflow,
    /// Extra space after each glyph but a line's last, in pixels; may be negative. Zero by default.
    pub letter_spacing: f32,
}

impl<'t> Label<'t> {
    /// `text` in the body font and `color`.
    pub const fn new(text: &'t str, color: Color) -> Self {
        Self {
            text,
            color,
            size: TextSize::Body,
            font: None,
            align: Align::Start,
            overflow: Overflow::Ellipsis,
            letter_spacing: 0.0,
        }
    }

    /// Sets the space after each glyph, as the text is measured and drawn.
    pub const fn letter_spacing(mut self, letter_spacing: f32) -> Self {
        self.letter_spacing = letter_spacing;
        self
    }

    /// Sets the text size.
    pub const fn size(mut self, size: TextSize) -> Self {
        self.size = size;
        self
    }

    /// Uses the bold size.
    pub const fn strong(self) -> Self {
        self.size(TextSize::Strong)
    }

    /// Uses the small size.
    pub const fn small(self) -> Self {
        self.size(TextSize::Small)
    }

    /// Uses `font` instead of a theme font.
    pub const fn font(mut self, font: &'t Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Sets the alignment.
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Centres the text.
    pub const fn centered(self) -> Self {
        self.align(Align::Center)
    }

    /// Sets the overflow behaviour.
    pub const fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// The width of the widest line of the text, with line breaks honoured.
    pub fn width<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> f32 {
        let fonts = ui.fonts();
        let font = self.font.unwrap_or_else(|| fonts.of(self.size));
        let was = ui.track(self.letter_spacing);
        let width = ui.lines_width(self.text, font);
        ui.track(was);
        width
    }

    /// How many lines the text takes when set in `width`: wrapped for [`Overflow::Wrap`], else
    /// one per line break.
    pub fn lines<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, width: f32) -> usize {
        let fonts = ui.fonts();
        let font = self.font.unwrap_or_else(|| fonts.of(self.size));
        match self.overflow {
            Overflow::Wrap(_) => {
                let was = ui.track(self.letter_spacing);
                let lines = ui.wrapped_lines(self.text, font, width);
                ui.track(was);
                lines
            }
            _ => hard_lines(self.text).count(),
        }
    }

    /// The height the text takes when set in `width`, as [`Self::paint`] draws it.
    #[allow(clippy::cast_precision_loss)]
    pub fn height<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, width: f32) -> f32 {
        let lines = self.lines(ui, width) as f32;
        match self.overflow {
            Overflow::Wrap(line) => line * lines,
            _ => {
                let fonts = ui.fonts();
                let font = self.font.unwrap_or_else(|| fonts.of(self.size));
                line_pitch(font) * lines
            }
        }
    }
}

impl<'t> Label<'t> {
    /// A label of `args`, formatted into a buffer the [`Ui`] keeps between frames when painted, so
    /// a number's readout needs no `String`. Style it like [`Label::new`].
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Label, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
    /// let at = aurea::Rect::new(0.0, 0.0, 80.0, 20.0);
    /// Label::fmt(format_args!("{:.1}%", 42.5_f32), ui.theme.palette.dim).small().paint(ui, at)
    /// # }
    /// ```
    pub const fn fmt(args: fmt::Arguments<'t>, color: Color) -> FmtLabel<'t> {
        FmtLabel {
            args,
            style: Label::new("", color),
        }
    }
}

/// A [`Label`] whose text is formatted when it is painted; see [`Label::fmt`].
#[derive(Clone, Copy, Debug)]
#[must_use = "nothing is drawn until it is painted"]
pub struct FmtLabel<'t> {
    args: fmt::Arguments<'t>,
    style: Label<'t>,
}

impl<'t> FmtLabel<'t> {
    /// Sets the text size.
    pub const fn size(mut self, size: TextSize) -> Self {
        self.style = self.style.size(size);
        self
    }

    /// Uses the bold size.
    pub const fn strong(self) -> Self {
        self.size(TextSize::Strong)
    }

    /// Uses the small size.
    pub const fn small(self) -> Self {
        self.size(TextSize::Small)
    }

    /// Uses `font` instead of a theme font.
    pub const fn font(mut self, font: &'t Font) -> Self {
        self.style = self.style.font(font);
        self
    }

    /// Sets the alignment.
    pub const fn align(mut self, align: Align) -> Self {
        self.style = self.style.align(align);
        self
    }

    /// Centres the text.
    pub const fn centered(self) -> Self {
        self.align(Align::Center)
    }

    /// Sets what happens to text wider than the rect.
    pub const fn overflow(mut self, overflow: Overflow) -> Self {
        self.style = self.style.overflow(overflow);
        self
    }

    /// Sets the space after each glyph, as [`Label::letter_spacing`].
    pub const fn letter_spacing(mut self, letter_spacing: f32) -> Self {
        self.style = self.style.letter_spacing(letter_spacing);
        self
    }

    /// Formats the text and draws it into `rect`.
    pub fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let mut text = mem::take(&mut ui.state.formatted);
        text.clear();
        let drawn = match text.write_fmt(self.args) {
            Ok(()) => Label {
                text: &text,
                ..self.style
            }
            .paint(ui, rect),
            Err(_) => Ok(()),
        };
        ui.state.formatted = text;
        drawn
    }
}

impl Label<'_> {
    /// Draws the label into `rect`, without [`Component`] in scope.
    pub fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        Component::paint(self, ui, rect)
    }
}

impl Component for Label<'_> {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let fonts = ui.fonts();
        let font = self.font.unwrap_or_else(|| fonts.of(self.size));
        let was = ui.track(self.letter_spacing);
        let drawn = match self.overflow {
            Overflow::Ellipsis => ui
                .text_clipped(self.text, rect, font, self.color, self.align)
                .map(drop),
            Overflow::Wrap(line) => ui
                .text_wrapped(self.text, rect, font, self.color, line)
                .map(drop),
            Overflow::Visible => ui.text(self.text, rect, font, self.color, self.align),
        };
        ui.track(was);
        drawn
    }
}

/// What an icon is drawn from.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum IconSource<'t> {
    /// One of the built-in line icons.
    Builtin(Icon),
    /// Any vector image, `currentColor` taking the icon's colour.
    Vector(&'t VectorImage),
    /// A bitmap, drawn as it is; the colour is ignored.
    Image(&'t Image),
}

impl From<Icon> for IconSource<'_> {
    fn from(icon: Icon) -> Self {
        Self::Builtin(icon)
    }
}

impl<'t> From<&'t VectorImage> for IconSource<'t> {
    fn from(image: &'t VectorImage) -> Self {
        Self::Vector(image)
    }
}

impl<'t> From<&'t Image> for IconSource<'t> {
    fn from(image: &'t Image) -> Self {
        Self::Image(image)
    }
}

/// An icon, fitted and centred in its rect, keeping its shape.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct IconMark<'t> {
    /// What to draw.
    pub source: IconSource<'t>,
    /// Colour for builtin and vector icons.
    pub color: Color,
}

impl<'t> IconMark<'t> {
    /// An icon from `source` in `color`.
    pub fn new(source: impl Into<IconSource<'t>>, color: Color) -> Self {
        Self {
            source: source.into(),
            color,
        }
    }
}

impl Component for IconMark<'_> {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        match self.source {
            IconSource::Builtin(icon) => icon.draw(ui.ctx, rect, self.color),
            IconSource::Vector(image) => image.draw(ui.ctx, rect, self.color),
            IconSource::Image(image) => {
                let (w, h) = (image.width as f32, image.height as f32);
                if w <= 0.0 || h <= 0.0 {
                    return Ok(());
                }
                let scale = (rect.width / w).min(rect.height / h);
                let (dw, dh) = (w * scale, h * scale);
                let at = Rect::new(
                    rect.x + (rect.width - dw) / 2.0,
                    rect.y + (rect.height - dh) / 2.0,
                    dw,
                    dh,
                );
                ui.ctx.draw_image_rect(image, at)
            }
        }
    }
}

/// The glyphs a [`Mark`] draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarkShape {
    /// Check mark.
    Check,
    /// Chevron pointing down.
    ChevronDown,
    /// Chevron pointing up.
    ChevronUp,
    /// Chevron pointing left.
    ChevronLeft,
    /// Chevron pointing right.
    ChevronRight,
    /// Diagonal cross.
    Cross,
    /// Horizontal line.
    Minus,
    /// Horizontal and vertical lines.
    Plus,
}

/// A small line glyph, drawn in a square centred in its rect.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Mark {
    /// Which glyph to draw.
    pub shape: MarkShape,
    /// Stroke colour.
    pub color: Color,
    /// Line width as a share of the glyph's size.
    pub weight: f32,
    /// How much of the stroke is drawn, `0..=1`, so a tick can draw itself in.
    pub progress: f32,
}

impl Mark {
    /// A `shape` in `color`, drawn in full.
    pub const fn new(shape: MarkShape, color: Color) -> Self {
        Self {
            shape,
            color,
            weight: 0.12,
            progress: 1.0,
        }
    }

    /// Sets the line width.
    pub const fn weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    /// Sets how much of the stroke is drawn.
    pub const fn progress(mut self, progress: f32) -> Self {
        self.progress = progress;
        self
    }

    fn strokes(self) -> &'static [&'static [(f32, f32)]] {
        match self.shape {
            MarkShape::Check => &[&[(0.20, 0.52), (0.42, 0.72), (0.80, 0.30)]],
            MarkShape::ChevronDown => &[&[(0.25, 0.38), (0.5, 0.63), (0.75, 0.38)]],
            MarkShape::ChevronUp => &[&[(0.25, 0.62), (0.5, 0.37), (0.75, 0.62)]],
            MarkShape::ChevronLeft => &[&[(0.62, 0.25), (0.37, 0.5), (0.62, 0.75)]],
            MarkShape::ChevronRight => &[&[(0.38, 0.25), (0.63, 0.5), (0.38, 0.75)]],
            MarkShape::Cross => &[&[(0.28, 0.28), (0.72, 0.72)], &[(0.72, 0.28), (0.28, 0.72)]],
            MarkShape::Minus => &[&[(0.25, 0.5), (0.75, 0.5)]],
            MarkShape::Plus => &[&[(0.25, 0.5), (0.75, 0.5)], &[(0.5, 0.25), (0.5, 0.75)]],
        }
    }
}

impl Component for Mark {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let side = rect.width.min(rect.height);
        let square = rect.centered(side, side);
        let at = |(x, y): (f32, f32)| Point::new(square.x + x * side, square.y + y * side);
        let width = (side * self.weight).max(1.0);
        for stroke in self.strokes() {
            let mut points = [Point::default(); 4];
            let n = drawn(stroke, self.progress.clamp(0.0, 1.0), &mut points);
            for p in &mut points[..n] {
                *p = at((p.x, p.y));
            }
            if n >= 2 {
                ui.polyline(&points[..n], width, self.color)?;
            }
        }
        Ok(())
    }
}

fn drawn(stroke: &[(f32, f32)], progress: f32, out: &mut [Point; 4]) -> usize {
    let len = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let total: f32 = stroke.windows(2).map(|w| len(w[0], w[1])).sum();
    let mut left = total * progress;
    let Some(&first) = stroke.first() else {
        return 0;
    };
    out[0] = Point::new(first.0, first.1);
    let mut n = 1;
    for w in stroke.windows(2) {
        if n >= out.len() || left <= 0.0 {
            break;
        }
        let l = len(w[0], w[1]);
        let t = if l > 0.0 { (left / l).min(1.0) } else { 1.0 };
        out[n] = Point::new(
            w[0].0 + (w[1].0 - w[0].0) * t,
            w[0].1 + (w[1].1 - w[0].1) * t,
        );
        n += 1;
        left -= l;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;

    #[test]
    fn a_mark_draws_in_by_length() {
        let mut out = [Point::default(); 4];
        let stroke = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)];
        assert_eq!(drawn(&stroke, 1.0, &mut out), 3);
        assert_eq!(drawn(&stroke, 0.25, &mut out), 2);
        assert_eq!(out[1], Point::new(0.5, 0.0));
        assert_eq!(drawn(&stroke, 0.75, &mut out), 3);
        assert_eq!(out[2], Point::new(1.0, 0.5));
    }

    #[test]
    fn a_formatted_label_writes_what_format_gives() {
        let c = Color::rgb(200, 200, 200);
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let at = Rect::new(0.0, 0.0, 100.0, 20.0);
            Label::fmt(format_args!("{:.2}% of {}", 12.345_f32, "x"), c)
                .paint(ui, at)
                .expect("draw");
            assert_eq!(ui.state.formatted, format!("{:.2}% of {}", 12.345_f32, "x"));
            Label::fmt(format_args!("{}", 7), c)
                .paint(ui, at)
                .expect("draw");
            assert_eq!(ui.state.formatted, "7", "the buffer is reused");
        });
    }

    #[test]
    fn letter_spacing_adds_to_a_label_between_its_glyphs_only() {
        let c = Color::rgb(200, 200, 200);
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let plain = Label::new("abcd", c).width(ui);
            let spaced = Label::new("abcd", c).letter_spacing(3.0).width(ui);
            assert!((spaced - plain - 9.0).abs() < 0.01, "{plain} {spaced}");
            assert_eq!(Label::new("abcd", c).width(ui), plain, "and no more after");
        });
    }

    #[test]
    fn a_wrapped_label_with_letter_spacing_breaks_when_the_run_is_too_wide() {
        let c = Color::rgb(200, 200, 200);
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            for spacing in [0.0, 2.0, 6.0] {
                let label = Label::new("aa bb cc dd ee ff", c)
                    .letter_spacing(spacing)
                    .overflow(Overflow::Wrap(20.0));
                let width = label.width(ui);
                assert_eq!(label.lines(ui, width + 0.5), 1, "{spacing}");
                assert!(label.lines(ui, width - 1.0) > 1, "{spacing}");
            }
        });
    }

    #[test]
    fn a_line_break_is_a_line_and_measures_as_one() {
        let c = Color::rgb(200, 200, 200);
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let one = Label::new("ab", c).height(ui, 100.0);
            let two = Label::new("ab\r\ncd", c).height(ui, 100.0);
            assert_eq!(two, one * 2.0);
            assert_eq!(
                Label::new("ab\ncd", c).width(ui),
                Label::new("ab", c)
                    .width(ui)
                    .max(Label::new("cd", c).width(ui)),
            );
            let wrap = Label::new("aa\n\nbb", c).overflow(Overflow::Wrap(20.0));
            assert_eq!(
                wrap.lines(ui, 1000.0),
                3,
                "an empty paragraph keeps its line"
            );
            let words = Label::new("aaa bbb", c).overflow(Overflow::Wrap(20.0));
            let one = Label::new("aaa", c)
                .width(ui)
                .max(Label::new("bbb", c).width(ui));
            assert_eq!(words.lines(ui, one), 2, "wrapped at the words");
        });
        rig.frame(|ui| {
            Label::new("one\ttwo\u{7}\nthree", c)
                .overflow(Overflow::Ellipsis)
                .paint(ui, Rect::new(0.0, 0.0, 30.0, 60.0))
                .expect("draws")
        });
    }

    #[test]
    fn a_word_wider_than_its_wrapped_label_stays_in_the_label() {
        let c = Color::rgb(200, 200, 200);
        let mut rig = Rig::<u8>::new(200, 100).still();
        let cell = Rect::new(20.0, 20.0, 40.0, 60.0);
        rig.frame(|ui| {
            Label::new("Containers", c)
                .small()
                .overflow(Overflow::Wrap(15.0))
                .paint(ui, cell)
                .expect("draws")
        });
        let blank = rig.pixel(190, 90);
        let drawn = |x: u32, y: u32| rig.pixel(x, y) != blank;
        assert!(
            (20..60).any(|x| (20..80).any(|y| drawn(x, y))),
            "drawn in the cell"
        );
        assert!(
            (60..200).all(|x| (0..100).all(|y| !drawn(x, y))),
            "nothing past it"
        );
    }
}
