//! The middle layer: small pieces that follow input, built from [`paint`](super::paint) and used by
//! the widgets.

pub(crate) mod editable;
mod pan_zoom;
#[cfg(feature = "ui-graph")]
mod plot_view;

pub use editable::{EditMenuLabels, EditRow, EditableText, TextOutcome};
pub use pan_zoom::PanZoom;
#[cfg(feature = "ui-graph")]
pub use plot_view::PlotView;

use super::frame::{Eased, Ui};
use super::paint::{Component, Shadow, Surface};
use super::state::WidgetId;
use super::theme::Theme;
use crate::AureaResult;
use crate::render::{Color, Rect};

/// A colour for each of rest, hover and press, blended by how far along each is, and faded when
/// disabled.
///
/// ```
/// use aurea::render::Color;
/// use aurea::ui::{Eased, StateColors};
///
/// let colors = StateColors::new(
///     Color::rgb(0, 0, 0),
///     Color::rgb(100, 100, 100),
///     Color::rgb(200, 200, 200),
/// );
/// let hovered = Eased::new(1.0, 0.0, 0.0, 1.0);
/// assert_eq!(colors.at(hovered), Color::rgb(100, 100, 100));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct StateColors {
    /// Colour at rest.
    pub rest: Color,
    /// Colour under the pointer.
    pub hover: Color,
    /// Colour while pressed.
    pub pressed: Color,
}

crate::ui::builders::builders!(StateColors {
    rest: Color,
    hover: Color,
    pressed: Color,
});

impl StateColors {
    /// Creates colours for rest, hover and press.
    pub const fn new(rest: Color, hover: Color, pressed: Color) -> Self {
        Self {
            rest,
            hover,
            pressed,
        }
    }

    /// The same colour whatever the state.
    pub const fn same(color: Color) -> Self {
        Self::new(color, color, color)
    }

    /// The colour for `state`.
    pub fn at(&self, state: Eased) -> Color {
        self.rest
            .mix(self.hover, state.hover)
            .mix(self.pressed, state.press)
            .fade(state.enabled)
    }
}

/// The ring around what has keyboard focus, `amount` of the way in.
///
/// ```rust,no_run
/// # use aurea::ui::{Component, FocusRing, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let ring = FocusRing::new(ui.theme, 6.0, 1.0);
/// ring.paint(ui, aurea::Rect::new(20.0, 20.0, 80.0, 30.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct FocusRing {
    /// Ring colour.
    pub color: Color,
    /// Ring width.
    pub width: f32,
    /// Space between the ring and what it surrounds.
    pub gap: f32,
    /// The corner radius of what it surrounds; the ring's follows it.
    pub radius: f32,
    /// How far in the ring is, from 0 to 1.
    pub amount: f32,
}

crate::ui::builders::builders!(FocusRing {
    color: Color,
    width: f32,
    gap: f32,
    radius: f32,
    amount: f32,
});

impl FocusRing {
    /// Ring in the theme's focus colour and width.
    pub fn new(theme: &Theme, radius: f32, amount: f32) -> Self {
        Self {
            color: theme.palette.focus,
            width: theme.focus_width,
            gap: 1.0,
            radius,
            amount,
        }
    }
}

impl Component for FocusRing {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        if self.amount <= 0.0 {
            return Ok(());
        }
        let out = self.gap + self.width;
        let radius = self.radius.min(rect.width / 2.0).min(rect.height / 2.0) + out;
        ui.border(
            rect.inset(-out),
            radius,
            self.width,
            self.color.fade(self.amount),
        )
    }
}

/// A rounded bar across the middle of its rect, filled over part of its length: a slider's groove,
/// a progress bar, a level meter.
///
/// ```
/// use aurea::render::Color;
/// use aurea::ui::Track;
/// use aurea::Rect;
///
/// let track = Track::new(0.25, Color::rgb(40, 40, 40), Color::rgb(90, 140, 255)).thickness(4.0);
/// let bar = track.bar(Rect::new(0.0, 0.0, 200.0, 20.0));
/// assert_eq!((bar.y, bar.height), (8.0, 4.0));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Track {
    /// Where the filled part starts and ends, as shares of the length.
    pub from: f32,
    /// End of the filled part.
    pub to: f32,
    /// Bar height, width when vertical; `None` fills the rect.
    pub thickness: Option<f32>,
    /// Runs up from the bottom.
    pub vertical: bool,
    /// Colour of the unfilled part.
    pub empty: Color,
    /// Colour of the filled part.
    pub filled: Color,
}

crate::ui::builders::builders!(Track {
    empty: Color,
    filled: Color,
});

impl Track {
    /// Filled from the start to `value` of the way.
    pub fn new(value: f32, empty: Color, filled: Color) -> Self {
        Self {
            from: 0.0,
            to: value,
            thickness: None,
            vertical: false,
            empty,
            filled,
        }
    }

    /// Filled between `from` and `to` of the way.
    pub fn span(mut self, from: f32, to: f32) -> Self {
        self.from = from;
        self.to = to;
        self
    }

    /// Sets the bar's height instead of filling the rect.
    pub fn thickness(mut self, thickness: f32) -> Self {
        self.thickness = Some(thickness);
        self
    }

    /// Runs up from the bottom.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// The bar's own rect inside `rect`.
    pub fn bar(&self, rect: Rect) -> Rect {
        if self.vertical {
            let w = self.thickness.unwrap_or(rect.width).min(rect.width);
            return rect.centered(w, rect.height);
        }
        let h = self.thickness.unwrap_or(rect.height).min(rect.height);
        rect.centered(rect.width, h)
    }
}

impl Component for Track {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let bar = self.bar(rect);
        let r = bar.width.min(bar.height) / 2.0;
        ui.round(bar, r, self.empty)?;
        let (a, b) = (self.from.clamp(0.0, 1.0), self.to.clamp(0.0, 1.0));
        if b > a {
            let filled = if self.vertical {
                Rect::new(
                    bar.x,
                    bar.bottom() - bar.height * b,
                    bar.width,
                    bar.height * (b - a),
                )
            } else {
                Rect::new(
                    bar.x + bar.width * a,
                    bar.y,
                    bar.width * (b - a),
                    bar.height,
                )
            };
            ui.round(filled, r, self.filled)?;
        }
        Ok(())
    }
}

/// A round handle centred in its rect.
///
/// ```rust,no_run
/// # use aurea::render::Color;
/// # use aurea::ui::{Component, Knob, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let knob = Knob::new(8.0, Color::rgb(240, 242, 246)).dot(0.4, Color::rgb(56, 92, 230));
/// knob.paint(ui, aurea::Rect::new(20.0, 20.0, 24.0, 24.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Knob {
    /// Radius in logical pixels.
    pub radius: f32,
    /// Fill colour.
    pub color: Color,
    /// Shadow under the knob, if any.
    pub shadow: Option<Shadow>,
    /// A dot in the middle: its share of the radius, and its colour.
    pub dot: Option<(f32, Color)>,
}

crate::ui::builders::builders!(Knob {
    radius: f32,
    color: Color,
});

impl Knob {
    /// Knob with no shadow or dot.
    pub const fn new(radius: f32, color: Color) -> Self {
        Self {
            radius,
            color,
            shadow: None,
            dot: None,
        }
    }

    /// Adds a shadow.
    pub const fn shadow(mut self, shadow: Shadow) -> Self {
        self.shadow = Some(shadow);
        self
    }

    /// Adds a dot of `share` of the radius in `color`.
    pub const fn dot(mut self, share: f32, color: Color) -> Self {
        self.dot = Some((share, color));
        self
    }
}

impl Component for Knob {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let c = rect.center();
        if let Some(s) = self.shadow {
            let r = self.radius + s.grow;
            let at = Rect::new(c.x + s.dx - r, c.y + s.dy - r, r * 2.0, r * 2.0);
            ui.shadow(at, r, s.blur, s.color)?;
        }
        ui.circle(c, self.radius, self.color)?;
        match self.dot {
            Some((share, color)) => ui.circle(c, self.radius * share, color),
            None => Ok(()),
        }
    }
}

/// The surface tooltips, menus and popovers sit on: raised, outlined and lifted by a shadow.
///
/// ```rust,no_run
/// # use aurea::ui::{Component, Theme, Ui, card};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let theme = Theme::dark();
/// card(&theme).paint(ui, aurea::Rect::new(20.0, 20.0, 180.0, 120.0))
/// # }
/// ```
pub fn card(theme: &Theme) -> Surface {
    let p = theme.palette;
    Surface::new(p.raised.mix(p.hover, 0.5))
        .radius(theme.radius.min(6.0))
        .border(theme.border_width, p.border)
        .shadow(Shadow::new(p.shadow).offset(0.0, 2.0).blur(8.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_bar_is_centred_and_kept_inside() {
        let t = Track::new(0.5, Color::rgb(0, 0, 0), Color::rgb(1, 1, 1)).thickness(4.0);
        assert_eq!(
            t.bar(Rect::new(0.0, 0.0, 100.0, 20.0)),
            Rect::new(0.0, 8.0, 100.0, 4.0)
        );
        assert_eq!(t.bar(Rect::new(0.0, 0.0, 100.0, 2.0)).height, 2.0);
    }
}
