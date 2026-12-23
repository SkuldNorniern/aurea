//! A slider: a [`Track`] and a [`Knob`].

use std::ops::RangeInclusive;

use super::Widget;
use super::look::Look;
use crate::AureaResult;
use crate::render::{Color, Point, Rect};
use crate::ui::accessibility::{Action, ActionData, set_numeric};
use crate::ui::component::{FocusRing, Knob, StateColors, Track};
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::{Component, Label, Shadow};
use crate::ui::state::{Channel, Interaction, Key, Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::KeyCode;

/// How a slider looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SliderStyle {
    /// Fill colours of the track, by state.
    pub track: StateColors,
    /// Colour of the filled part.
    pub filled: Color,
    /// Track thickness in pixels.
    pub thickness: f32,
    /// Knob colour.
    pub knob: Color,
    /// Knob radius in pixels.
    pub knob_radius: f32,
    /// Shadow under the knob, if any.
    pub knob_shadow: Option<Shadow>,
    /// The dot in the knob, brighter while held.
    pub dot: Color,
}

crate::ui::builders::builders!(SliderStyle {
    track: StateColors,
    filled: Color,
    thickness: f32,
    knob: Color,
    knob_radius: f32,
    knob_shadow: Option<Shadow>,
    dot: Color,
});

impl SliderStyle {
    /// Creates the default style from `theme`.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            track: StateColors::new(p.raised, p.hover, p.hover),
            filled: p.accent,
            thickness: 4.0,
            knob: p.knob,
            knob_radius: 9.0,
            knob_shadow: Some(Shadow::new(p.shadow).grow(1.0)),
            dot: p.accent,
        }
    }
}

/// Slider over a range, horizontal unless [`Slider::vertical`].
///
/// ```rust,no_run
/// # use aurea::ui::{Slider, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, exposure: &mut f32) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 200.0, 24.0);
/// // Filled out from 0 either way; a double click puts it back to 0.
/// Slider::new(exposure, -100.0..=100.0).origin(0.0).reset_to(0.0).show(ui, 1, at)?;
/// # Ok(())
/// # }
/// ```
///
/// The value is kept inside the range, which may run high to low. A range of one number holds it
/// there. A NaN value goes to the range's start, a NaN or infinite end of the range takes the
/// other end's place.
#[derive(Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct Slider<'v> {
    value: &'v mut f32,
    range: RangeInclusive<f32>,
    step: Option<f32>,
    origin: Option<f32>,
    reset: Option<f32>,
    style: Option<SliderStyle>,
    enabled: bool,
    vertical: bool,
    readout: Option<&'v str>,
    readout_width: f32,
    fine: f32,
    label: Option<&'v str>,
}

/// Width of the readout beside a horizontal slider.
const READOUT_WIDTH: f32 = 44.0;

/// Geometry and native colors supplied to a custom slider track painter.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SliderTrack {
    /// The bar along the groove, where the track is drawn.
    pub rect: Rect,
    /// The fill span and colours of the bar.
    pub track: Track,
    /// Knob position, 0 at the start to 1 at the end.
    pub position: f32,
    /// Whether the track is drawn enabled.
    pub enabled: bool,
    /// Opacity from the enabled fade. [`Slider::show_with_track`] sets the drawing context to it
    /// before the painter runs.
    pub opacity: f32,
}

/// What a [`Slider`] draws, from [`Slider::look`].
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct SliderParts<'v> {
    /// Where the value sits along the groove, 0 at the start to 1 at the end, eased as it moves.
    pub position: f32,
    /// Where the fill starts, as a share, when an origin is set.
    pub origin: Option<f32>,
    /// The knob, at its hover and press size.
    pub knob: Rect,
    /// Where the knob's centre travels.
    pub groove: Rect,
    /// The bar drawn along the groove.
    pub bar: Rect,
    /// The bar's fill and colours.
    pub track: Track,
    /// The text beside the track, if any.
    pub readout: Option<&'v str>,
    /// The strip the readout is in, if any.
    pub readout_rect: Option<Rect>,
    /// Whether it runs bottom to top.
    pub vertical: bool,
    /// Whether it takes input; the default look fades when not.
    pub enabled: bool,
    /// The style it draws with, the theme's unless one was given.
    pub style: SliderStyle,
}

const LAST_X: Channel = Channel::Custom(1);
const RESET_HELD: Channel = Channel::Custom(2);

impl<'v> Slider<'v> {
    /// Creates a slider editing `value` over `range`.
    pub fn new(value: &'v mut f32, range: RangeInclusive<f32>) -> Self {
        Self {
            value,
            range: finite_range(range),
            step: None,
            origin: None,
            reset: None,
            style: None,
            enabled: true,
            vertical: false,
            readout: None,
            readout_width: READOUT_WIDTH,
            fine: 0.1,
            label: None,
        }
    }

    /// What screen readers call the slider, such as `Volume`. It is not drawn.
    pub fn accessible_name(mut self, name: &'v str) -> Self {
        self.label = Some(name);
        self
    }

    /// Old name of [`accessible_name`](Self::accessible_name).
    #[deprecated(since = "0.2.0", note = "use `accessible_name`")]
    pub fn label(self, label: &'v str) -> Self {
        self.accessible_name(label)
    }

    /// Shows `text` beside the track: at the right of a horizontal slider, under a vertical one.
    /// The track keeps the input.
    pub fn readout(mut self, text: &'v str) -> Self {
        self.readout = Some(text);
        self
    }

    /// How wide the readout beside a horizontal slider is, for longer text such as `-12.0 dB`.
    pub fn readout_width(mut self, width: f32) -> Self {
        self.readout_width = width.max(0.0);
        self
    }

    /// Runs bottom to top, for a fader.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// Fill from `origin` to the value rather than from the start: a neutral middle, like 0 in -100
    /// to 100. NaN and infinity are ignored.
    pub fn origin(mut self, origin: f32) -> Self {
        self.origin = Some(origin).filter(|v| v.is_finite());
        self
    }

    /// How much slower a drag with Shift held moves it, as a share of a plain drag; 0.1 by default.
    /// NaN, infinity and less than zero count as zero.
    pub fn fine(mut self, share: f32) -> Self {
        self.fine = if share.is_finite() {
            share.max(0.0)
        } else {
            0.0
        };
        self
    }

    /// A double click sets the value back to `value`. Holding the press after it keeps the value
    /// there until release. NaN and infinity are ignored.
    pub fn reset_to(mut self, value: f32) -> Self {
        self.reset = Some(value).filter(|v| v.is_finite());
        self
    }

    /// Values snap to multiples of `step` from the range's start, and the arrow keys move by it.
    /// A step that is zero, negative, NaN or infinite means no step.
    pub fn step(mut self, step: f32) -> Self {
        self.step = (step.is_finite() && step > 0.0).then_some(step);
        self
    }

    /// Keeps the value whole, for a range that starts on a whole number.
    pub fn integer(self) -> Self {
        self.step(1.0)
    }

    /// Sets the style.
    pub fn style(mut self, style: SliderStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Sets whether the slider takes input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the slider as `id` at `rect`.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        Widget::show(self, ui, id, rect)
    }

    /// Takes the input as [`Slider::show`] does and works out what it would draw, without drawing:
    /// the app draws it, or [`Look::paint_default`] does, or its pieces [`Look::paint_track`],
    /// [`Look::paint_knob`] and [`Look::paint_readout`]. To swap only the track, draw it clipped to
    /// [`Look::track_view`]'s rect, then [`Look::paint_knob`] and [`Look::paint_readout`].
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Slider, Ui};
    /// # use aurea::render::Color;
    /// # fn f(ui: &mut Ui<'_, u8>, level: &mut f32) -> aurea::AureaResult<()> {
    /// let at = aurea::Rect::new(0.0, 0.0, 200.0, 24.0);
    /// let slider = Slider::new(level, 0.0..=1.0).look(ui, 1, at);
    /// ui.fill(slider.rect, Color::rgb(0, 200, 0))?;
    /// slider.paint_knob(ui)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn look<Id: WidgetId>(
        mut self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> Look<SliderParts<'v>> {
        let style = self.style.unwrap_or_else(|| SliderStyle::new(ui.theme));
        let (area, strip) = self.split_readout(rect, ui.theme.text_size * 1.4);
        let r = style.knob_radius.min(self.across(area) / 2.0);
        let input = ui.interact(id, 0, area, Sense::Adjust, self.enabled);
        let mut response = Response::new(rect, input);
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let span = hi - lo;
        let before = *self.value;
        self.accessibility(ui, id, (lo, hi));
        let groove = self.groove(area, r);
        if input.held {
            if let Some(at) = ui.pointer() {
                self.pointer(ui, id, groove, (lo, span), at);
            }
        } else {
            // a release that came with the last move, before this frame
            if self.enabled
                && let Some(at) = ui.let_go_at(id, 0)
            {
                self.pointer(ui, id, groove, (lo, span), at);
            }
            ui.set_animated(id, 0, RESET_HELD, 0.0);
        }
        if input.focused {
            self.keys(ui, span);
        }
        self.wheel(ui, input, (lo, hi));
        *self.value = snap(*self.value, lo, hi, self.step);
        self.describe_accessibility(ui, id, (lo, hi));
        if (*self.value - before).abs() > f32::EPSILON {
            response.changed = true;
            ui.mark_changed();
        }

        let t = if span != 0.0 {
            (*self.value - lo) / span
        } else {
            0.0
        };
        let state = ui.eased(id, 0, input);
        let shown = if input.held {
            ui.set_animated(id, 0, Channel::Value, t);
            t
        } else {
            let rate = ui.theme.motion.slide * 1.6;
            ui.animate(id, 0, Channel::Value, t, rate)
        };
        let empty = style.track.at(state);
        let filled = if self.enabled {
            style.filled
        } else {
            empty.mix(ui.theme.palette.dim, 0.5)
        };
        let origin = self.origin.map(|origin| {
            if span != 0.0 {
                ((origin.clamp(lo.min(hi), lo.max(hi)) - lo) / span).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        let from = origin.unwrap_or(0.0);
        let track = Track {
            vertical: self.vertical,
            ..Track::new(shown, empty, filled)
                .span(from.min(shown), from.max(shown))
                .thickness(style.thickness)
        };
        let bar = track.bar(groove);
        let size = r * (1.0 + 0.12 * state.hover - 0.08 * state.press);
        let (x, y) = self.knob_center(area, groove, shown);
        let knob = Rect::new(x - size, y - size, size * 2.0, size * 2.0);
        Look {
            rect: area,
            state,
            held_at: ui.held_at(id, 0),
            response,
            parts: SliderParts {
                position: shown,
                origin,
                knob,
                groove,
                bar,
                track,
                readout: self.readout,
                readout_rect: strip,
                vertical: self.vertical,
                enabled: self.enabled,
                style,
            },
        }
    }

    /// Replaces only the track drawing, retaining native input, knob and focus. The same without a
    /// closure is [`Self::look`]:
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Slider, Ui};
    /// # use aurea::render::{Color, LinearGradient, Point, Rect};
    /// # fn hue(ui: &mut Ui<'_>, value: &mut f32) -> aurea::AureaResult<()> {
    /// let at = Rect::new(0.0, 0.0, 200.0, 24.0);
    /// let look = Slider::new(value, 0.0..=1.0).look(ui, 1, at);
    /// let bar = look.parts.bar;
    /// let mut clip = ui.begin_clip(bar)?;
    /// clip.ui().ctx.set_alpha(look.state.enabled)?;
    /// clip.ui().ctx.fill_linear_gradient(
    ///     &LinearGradient::new(Point::new(bar.x, bar.y), Point::new(bar.right(), bar.y))
    ///         .stop(0.0, Color::rgb(255, 0, 0))
    ///         .stop(1.0, Color::rgb(0, 0, 255)),
    ///     bar,
    /// )?;
    /// clip.end()?;
    /// look.paint_knob(ui)?;
    /// look.paint_readout(ui)?;
    /// # Ok(()) }
    /// ```
    pub fn show_with_track<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        painter: impl FnOnce(&mut Ui<'_, Id>, SliderTrack) -> AureaResult<()>,
    ) -> AureaResult<Response> {
        let look = self.look(ui, id, rect);
        ui.clipped(look.parts.bar, |ui| {
            ui.ctx.set_alpha(look.state.enabled)?;
            painter(ui, look.track_view())
        })?;
        look.paint_knob(ui)?;
        look.paint_readout(ui)?;
        Ok(look.response)
    }

    fn pointer<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        groove: Rect,
        (lo, span): (f32, f32),
        at: Point,
    ) {
        let press = ui.press(id, 0);
        let resetting = ui.state.tweens.get((Key::new(id, 0), RESET_HELD));
        let double = press.is_some_and(|press| press.clicks >= 2);
        if let Some(reset) = self.reset
            && (double || resetting.is_some_and(|held| held > 0.5))
        {
            ui.set_animated(id, 0, RESET_HELD, 1.0);
            *self.value = reset;
            return;
        }
        let (along, length) = if self.vertical {
            (groove.bottom() - at.y, groove.height.max(1.0))
        } else {
            (at.x - groove.x, groove.width.max(1.0))
        };
        match ui.state.tweens.get((Key::new(id, 0), LAST_X)) {
            Some(last) if ui.modifiers().shift && press.is_none() => {
                *self.value += (along - last) / length * span * self.fine;
            }
            _ => *self.value = lo + (along / length).clamp(0.0, 1.0) * span,
        }
        ui.set_animated(id, 0, LAST_X, along);
    }

    fn wheel<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        input: Interaction,
        (lo, hi): (f32, f32),
    ) {
        if input.enabled && input.hovered {
            let step = self.step.map_or((hi - lo).abs() / 100.0, f32::abs);
            if step.is_finite() && step > 0.0 {
                // up moves toward `hi`, along the bar, whichever end is larger
                let way = toward(lo, hi);
                let previous = snap(*self.value, lo, hi, self.step);
                let (low, high) = (lo.min(hi), lo.max(hi));
                let steps =
                    ui.take_wheel_steps((hi - previous) * way / step, (previous - lo) * way / step);
                if steps != 0 {
                    *self.value = (previous + steps as f32 * step * way).clamp(low, high);
                }
            }
        }
    }

    /// Arrows and pages move the knob along the bar, so on a range from high to low, Right lowers
    /// the value. Home and End go to the range's start and end.
    fn keys<Id: WidgetId>(&mut self, ui: &Ui<'_, Id>, span: f32) {
        let way = toward(0.0, span);
        let step = self.step.map_or(span.abs() / 100.0, f32::abs);
        let page = (step * 10.0).max(span.abs() / 10.0) * way;
        let step = step * way;
        for (key, _) in ui.keys() {
            *self.value += match key {
                KeyCode::Left | KeyCode::Down => -step,
                KeyCode::Right | KeyCode::Up => step,
                KeyCode::PageDown => -page,
                KeyCode::PageUp => page,
                KeyCode::Home => f32::NEG_INFINITY * way,
                KeyCode::End => f32::INFINITY * way,
                _ => 0.0,
            };
        }
    }
}

impl<Id: WidgetId> Widget<Id> for Slider<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        Ok(look.response)
    }
}

impl Slider<'_> {
    fn across(&self, rect: Rect) -> f32 {
        if self.vertical {
            rect.width
        } else {
            rect.height
        }
    }

    /// The track area and, with a readout, the strip its text takes.
    fn split_readout(&self, rect: Rect, line: f32) -> (Rect, Option<Rect>) {
        match self.readout {
            None => (rect, None),
            Some(_) if self.vertical => {
                let (text, track) = rect.split_bottom(line, 0.0);
                (track, Some(text))
            }
            Some(_) => {
                let (text, track) = rect.split_right(self.readout_width, 0.0);
                (track, Some(text))
            }
        }
    }

    fn groove(&self, rect: Rect, r: f32) -> Rect {
        if self.vertical {
            rect.inset_xy(0.0, r)
        } else {
            rect.inset_xy(r, 0.0)
        }
    }

    fn knob_center(&self, rect: Rect, groove: Rect, shown: f32) -> (f32, f32) {
        if self.vertical {
            (rect.center().x, groove.bottom() - groove.height * shown)
        } else {
            (groove.x + groove.width * shown, rect.center().y)
        }
    }
}

impl Look<SliderParts<'_>> {
    /// The track, then the knob and the readout.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_track(ui)?;
        self.paint_knob(ui)?;
        self.paint_readout(ui)
    }

    /// The bar along the groove, filled from the origin to the value, clipped to the bar.
    pub fn paint_track<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let bar = self.parts.bar;
        let track = self.parts.track;
        ui.clipped(bar, |ui| track.paint(ui, bar))
    }

    /// The knob with its focus ring, its shadow and the dot in it.
    pub fn paint_knob<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let (state, style, at) = (self.state, &self.parts.style, self.parts.knob);
        let size = at.width / 2.0;
        FocusRing::new(ui.theme, size, state.focus).paint(ui, at)?;
        let fade = state.enabled;
        let dot = style.dot.fade(fade * (0.4 + 0.6 * state.press));
        let mut knob = Knob::new(size, style.knob.fade(fade)).dot(0.38, dot);
        if let Some(shadow) = style.knob_shadow {
            knob = knob.shadow(Shadow {
                color: shadow.color.fade(fade),
                ..shadow
            });
        }
        knob.paint(ui, at)
    }

    /// The readout text, in the strip beside or under the track.
    pub fn paint_readout<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        match (self.parts.readout, self.parts.readout_rect) {
            (Some(text), Some(strip)) => Label::new(text, ui.theme.palette.dim)
                .small()
                .centered()
                .paint(ui, strip),
            _ => Ok(()),
        }
    }

    /// The track as a [`SliderTrack`] painter gets it.
    pub fn track_view(&self) -> SliderTrack {
        SliderTrack {
            rect: self.parts.bar,
            track: self.parts.track,
            position: self.parts.position,
            enabled: self.parts.enabled,
            opacity: self.state.enabled,
        }
    }
}

impl Slider<'_> {
    fn accessibility<Id: WidgetId>(&mut self, ui: &mut Ui<'_, Id>, id: Id, (lo, hi): (f32, f32)) {
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        let step = self.step.unwrap_or((hi - lo) / 100.0);
        for action in ui.accessibility_actions(id, 0) {
            match (action.action, action.data) {
                (Action::Increment, _) => *self.value += step,
                (Action::Decrement, _) => *self.value -= step,
                (Action::SetValue, Some(ActionData::NumericValue(value)))
                    if value.is_finite() && lo.is_finite() && hi.is_finite() =>
                {
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        *self.value = value.clamp(f64::from(lo), f64::from(hi)) as f32;
                    }
                }
                _ => {}
            }
        }
    }
    fn describe_accessibility<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        (start, end): (f32, f32),
    ) {
        let (lo, hi) = (start.min(end), start.max(end));
        let step = self.step.unwrap_or((hi - lo) / 100.0);
        let (label, readout) = (self.label, self.readout);
        ui.with_accessible(id, 0, |node| {
            if let Some(label) = label
                && node.label() != Some(label)
            {
                node.set_label(label);
            }
            set_numeric(
                node,
                f64::from(snap(*self.value, start, end, self.step)),
                (f64::from(lo), f64::from(hi)),
            );
            node.set_numeric_value_step(f64::from(step));
            // a readout such as `-12.0 dB` says the value better than its share of the range
            if let Some(readout) = readout
                && node.value() != Some(readout)
            {
                node.set_value(readout);
            }
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
            node.add_action(Action::SetValue);
        });
    }
}

/// The ends of `range`, finite: an end that is NaN or infinite takes the other one's place, and
/// both take 0. NaN bounds would panic in `clamp` and reach the renderer.
pub(super) fn finite_range(range: RangeInclusive<f32>) -> RangeInclusive<f32> {
    let (start, end) = range.into_inner();
    match (start.is_finite(), end.is_finite()) {
        (true, true) => start..=end,
        (true, false) => start..=start,
        (false, true) => end..=end,
        (false, false) => 0.0..=0.0,
    }
}

/// 1 when `hi` is above `lo`, else -1: which way values run along the bar.
pub(super) fn toward(lo: f32, hi: f32) -> f32 {
    if hi < lo { -1.0 } else { 1.0 }
}

/// `value` clamped to the range `start..=end`, either way round, then rounded to a whole number of
/// `step`s from `start` when the step is usable. NaN becomes the start.
pub(super) fn snap(value: f32, start: f32, end: f32, step: Option<f32>) -> f32 {
    let (lo, hi) = (start.min(end), start.max(end));
    if value.is_nan() {
        return start;
    }
    let value = value.clamp(lo, hi);
    match step {
        Some(step) if step.is_finite() && step > 0.0 => {
            let step = step * toward(start, end);
            (start + ((value - start) / step).round() * step).clamp(lo, hi)
        }
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::UiState;
    use crate::ui::rig::Rig;
    use crate::window::{Modifiers, MouseButton, MouseButtons, PointerKind, WindowEvent};

    fn frame(raster: &mut CpuRasterizer, state: &mut UiState<u8>, value: &mut f32) {
        frame_fine(raster, state, value, 0.1);
    }

    fn frame_fine(raster: &mut CpuRasterizer, state: &mut UiState<u8>, value: &mut f32, fine: f32) {
        let theme = Theme::dark();
        let mut ctx = raster.begin_frame().expect("frame");
        {
            let mut ui = state.frame(&mut *ctx, &theme);
            Slider::new(value, -100.0..=100.0)
                .origin(0.0)
                .reset_to(0.0)
                .fine(fine)
                .show(&mut ui, 1, Rect::new(0.0, 0.0, 218.0, 24.0))
                .expect("draw");
        }
        drop(ctx);
        raster.end_frame().expect("end");
    }

    fn button(state: &mut UiState<u8>, x: f64, pressed: bool, clicks: u8) {
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed,
            modifiers: Modifiers::default(),
            x,
            y: 12.0,
            click_count: clicks,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
    }

    fn moved(state: &mut UiState<u8>, x: f64, shift: bool) {
        state.handle(&WindowEvent::MouseMove {
            x,
            y: 12.0,
            buttons: MouseButtons::from_bits(1),
            modifiers: Modifiers {
                shift,
                ..Modifiers::default()
            },
            pointer: PointerKind::Mouse,
            time: Default::default(),
        });
    }

    #[test]
    fn a_double_click_resets() {
        let (mut raster, mut state, mut value) =
            (CpuRasterizer::with_size((218, 24)), UiState::new(), 55.0);
        frame(&mut raster, &mut state, &mut value);
        button(&mut state, 150.0, true, 2);
        frame(&mut raster, &mut state, &mut value);
        assert_eq!(value, 0.0);
    }

    #[test]
    fn a_reset_holds_until_release() {
        let (mut raster, mut state, mut value) =
            (CpuRasterizer::with_size((218, 24)), UiState::new(), 55.0);
        frame(&mut raster, &mut state, &mut value);
        button(&mut state, 150.0, true, 2);
        frame(&mut raster, &mut state, &mut value);
        assert_eq!(value, 0.0);
        moved(&mut state, 180.0, false);
        frame(&mut raster, &mut state, &mut value);
        assert_eq!(value, 0.0, "held reset ignores the drag");
        button(&mut state, 180.0, false, 1);
        frame(&mut raster, &mut state, &mut value);
        button(&mut state, 180.0, true, 1);
        frame(&mut raster, &mut state, &mut value);
        assert!(
            value > 0.0,
            "a new press past the middle drags again: {value}"
        );
    }

    #[test]
    fn the_release_position_lands_whenever_the_slider_is_drawn() {
        // down and move, each with a frame after it or not, then up and a frame
        let schedules = [[false, false], [true, false], [true, true]];
        for [after_down, after_move] in schedules {
            for end in [200.0, 400.0] {
                let (mut raster, mut state, mut value) =
                    (CpuRasterizer::with_size((218, 24)), UiState::new(), 0.0);
                frame(&mut raster, &mut state, &mut value);
                button(&mut state, 109.0, true, 1);
                if after_down {
                    frame(&mut raster, &mut state, &mut value);
                }
                moved(&mut state, end, false);
                if after_move {
                    frame(&mut raster, &mut state, &mut value);
                }
                button(&mut state, end, false, 1);
                frame(&mut raster, &mut state, &mut value);
                let reached = if end > 218.0 {
                    value > 99.9
                } else {
                    value > 85.0
                };
                assert!(reached, "{after_down} {after_move}: {value} at {end}");
            }
        }
    }

    #[test]
    fn a_cancelled_drag_does_not_take_the_release_position() {
        let (mut raster, mut state, mut value) =
            (CpuRasterizer::with_size((218, 24)), UiState::new(), 0.0);
        frame(&mut raster, &mut state, &mut value);
        button(&mut state, 109.0, true, 1);
        frame(&mut raster, &mut state, &mut value);
        moved(&mut state, 30.0, false);
        state.handle(&WindowEvent::PressCancelled);
        button(&mut state, 30.0, false, 1);
        frame(&mut raster, &mut state, &mut value);
        assert!(value.abs() < 6.0, "kept what it had: {value}");
    }

    #[test]
    fn shift_drags_finely() {
        let (mut raster, mut state, mut value) =
            (CpuRasterizer::with_size((218, 24)), UiState::new(), 0.0);
        frame(&mut raster, &mut state, &mut value);
        // the middle, then the same move with and without shift
        button(&mut state, 109.0, true, 1);
        frame(&mut raster, &mut state, &mut value);
        assert!(value.abs() < 0.01, "{value}");
        moved(&mut state, 149.0, true);
        frame(&mut raster, &mut state, &mut value);
        let fine = value;
        moved(&mut state, 149.0, false);
        frame(&mut raster, &mut state, &mut value);
        assert!(value > 0.0, "plain: {value}");
        assert!(
            (fine - value * 0.1).abs() < 0.01,
            "fine {fine}, plain {value}"
        );
    }

    #[test]
    fn the_fill_starts_at_the_origin() {
        let (mut raster, mut state, mut value) =
            (CpuRasterizer::with_size((218, 24)), UiState::new(), -50.0);
        frame(&mut raster, &mut state, &mut value);
        let out = raster.frame_output().expect("pixels");
        let px = |x: usize| {
            let i = (12 * out.width as usize + x) * 4;
            u32::from(out.bytes()[i])
                + u32::from(out.bytes()[i + 1])
                + u32::from(out.bytes()[i + 2])
        };
        let accent = Theme::dark().palette.accent;
        let accent = u32::from(accent.r) + u32::from(accent.g) + u32::from(accent.b);
        assert!(px(80).abs_diff(accent) < 30, "filled left of the middle");
        assert!(px(160).abs_diff(accent) > 60, "empty right of it");
    }

    #[test]
    fn vertical_runs_bottom_to_top() {
        let theme = Theme::dark();
        let (mut raster, mut state, mut value) = (
            CpuRasterizer::with_size((24, 218)),
            UiState::<u8>::new(),
            0.0,
        );
        let mut draw = |state: &mut UiState<u8>, value: &mut f32| {
            let mut ctx = raster.begin_frame().expect("frame");
            {
                let mut ui = state.frame(&mut *ctx, &theme);
                Slider::new(value, 0.0..=100.0)
                    .vertical()
                    .show(&mut ui, 1, Rect::new(0.0, 0.0, 24.0, 218.0))
                    .expect("draw");
            }
            drop(ctx);
            raster.end_frame().expect("end");
        };
        draw(&mut state, &mut value);
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 12.0,
            y: 59.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        draw(&mut state, &mut value);
        assert!(value > 50.0, "the upper part reads high: {value}");
    }

    #[test]
    fn a_horizontal_readout_leaves_its_strip_out_of_the_track() {
        let (mut raster, mut state, mut value) = (
            CpuRasterizer::with_size((218, 24)),
            UiState::<u8>::new(),
            0.0,
        );
        let mut draw = |state: &mut UiState<u8>, value: &mut f32| {
            let theme = Theme::dark();
            let mut ctx = raster.begin_frame().expect("frame");
            {
                let mut ui = state.frame(&mut *ctx, &theme);
                Slider::new(value, -100.0..=100.0)
                    .origin(0.0)
                    .readout("0")
                    .show(&mut ui, 1, Rect::new(0.0, 0.0, 218.0, 24.0))
                    .expect("draw");
            }
            drop(ctx);
            raster.end_frame().expect("end");
        };
        draw(&mut state, &mut value);
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 200.0,
            y: 12.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        draw(&mut state, &mut value);
        assert_eq!(value, 0.0, "the readout strip is not the track");

        // left of the middle of a whole-width track, right of the shorter one's
        button(&mut state, 100.0, true, 1);
        draw(&mut state, &mut value);
        assert!(value > 0.0, "{value}");
    }

    #[test]
    fn a_vertical_readout_sits_under_the_track() {
        let theme = Theme::dark();
        let (mut raster, mut state, mut value) = (
            CpuRasterizer::with_size((24, 218)),
            UiState::<u8>::new(),
            0.0,
        );
        let mut draw = |state: &mut UiState<u8>, value: &mut f32| {
            let mut ctx = raster.begin_frame().expect("frame");
            {
                let mut ui = state.frame(&mut *ctx, &theme);
                Slider::new(value, 0.0..=100.0)
                    .vertical()
                    .readout("0")
                    .show(&mut ui, 1, Rect::new(0.0, 0.0, 24.0, 218.0))
                    .expect("draw");
            }
            drop(ctx);
            raster.end_frame().expect("end");
        };
        draw(&mut state, &mut value);
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 12.0,
            y: 217.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        draw(&mut state, &mut value);
        assert_eq!(value, 0.0, "the readout strip is not the track");
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: false,
            modifiers: Modifiers::default(),
            x: 12.0,
            y: 217.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        draw(&mut state, &mut value);
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 12.0,
            y: 59.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        draw(&mut state, &mut value);
        assert!(value > 50.0, "the track above it is: {value}");
    }

    #[test]
    fn snapping_keeps_to_the_range_and_the_step() {
        assert_eq!(snap(0.26, 0.0, 1.0, Some(0.25)), 0.25);
        assert_eq!(snap(7.0, 0.0, 1.0, None), 1.0);
        assert_eq!(snap(f32::NEG_INFINITY, 2.0, 4.0, Some(0.5)), 2.0);
        assert_eq!(snap(f32::NAN, 2.0, 4.0, None), 2.0);
        assert_eq!(snap(9.9, 0.0, 10.0, Some(3.0)), 9.0);
        assert_eq!(snap(0.37, 0.0, 1.0, Some(0.0)), 0.37);
        assert_eq!(snap(0.37, 0.0, 1.0, Some(f32::NAN)), 0.37);
        assert_eq!(snap(0.37, 0.0, 1.0, Some(-0.5)), 0.37);
    }

    #[test]
    fn a_high_to_low_range_counts_its_steps_from_its_start() {
        assert_eq!(snap(100.0, 100.0, 0.0, Some(30.0)), 100.0);
        assert_eq!(snap(75.0, 100.0, 0.0, Some(30.0)), 70.0);
        assert_eq!(snap(f32::NAN, 100.0, 0.0, None), 100.0);
    }

    #[test]
    fn keys_and_the_knob_follow_the_bar_on_a_high_to_low_range() {
        let mut rig: Rig = Rig::new(218, 24);
        let at = Rect::new(0.0, 0.0, 218.0, 24.0);
        let mut value = 50.0;
        let draw = |rig: &mut Rig, value: &mut f32| {
            rig.frame(|ui| {
                Slider::new(value, 100.0..=0.0)
                    .step(10.0)
                    .show(ui, 1, at)
                    .expect("draw");
            });
        };
        draw(&mut rig, &mut value);
        rig.key(KeyCode::Tab);
        draw(&mut rig, &mut value);
        rig.key(KeyCode::Right);
        draw(&mut rig, &mut value);
        assert_eq!(value, 40.0, "right moves toward the 0 end");
        rig.key(KeyCode::End);
        draw(&mut rig, &mut value);
        assert_eq!(value, 0.0);
        rig.key(KeyCode::Home);
        draw(&mut rig, &mut value);
        assert_eq!(value, 100.0);
    }

    #[test]
    fn look_draws_the_apps_look_and_still_drags() {
        let mut rig: Rig = Rig::new(218, 24);
        let at = Rect::new(0.0, 0.0, 218.0, 24.0);
        let mut value = 0.0;
        let draw = |rig: &mut Rig, value: &mut f32| {
            rig.frame(|ui| {
                let slider = Slider::new(value, -100.0..=100.0)
                    .origin(0.0)
                    .look(ui, 1, at);
                ui.fill(slider.rect, Color::rgb(0, 200, 0)).expect("draw");
            });
        };
        draw(&mut rig, &mut value);
        assert_eq!(rig.pixel(100, 12), [0, 200, 0, 255], "the app's look");
        rig.at(150.0, 12.0);
        draw(&mut rig, &mut value);
        rig.button(150.0, 12.0, true);
        draw(&mut rig, &mut value);
        rig.button(150.0, 12.0, false);
        draw(&mut rig, &mut value);
        assert!(
            value > 0.0,
            "a press right of the middle still sets it: {value}"
        );
    }
}
