//! A ruler along an edge: marks and numbers at a step that follows the zoom.

use super::look::Look;
use crate::AureaResult;
use crate::render::{Color, Font, Rect, Transform};
use crate::ui::frame::{Align, Eased, Response, Ui};
use crate::ui::state::WidgetId;
use std::f32::consts::FRAC_PI_2;
use std::fmt::Write;

/// Closest two numbered marks may come, in logical pixels.
const NUMBER_GAP: f32 = 56.0;
/// Closest two small marks may come.
const MARK_GAP: f32 = 6.0;
/// A numbered mark's length, as a share of the ruler's depth.
const LONG: f32 = 0.5;
/// A small mark's length, as a share of the ruler's depth.
const SHORT: f32 = 0.2;

/// Least room between two vertical numbers, in logical pixels.
const LABEL_GAP: f32 = 2.0;

/// A mark on the ruler: its place along it, its unit, and whether it carries a number.
struct Mark {
    at: f32,
    unit: f32,
    numbered: bool,
}

/// How far apart stacked digits sit.
fn stack_pitch(font: &Font) -> f32 {
    font.size * 1.1
}

/// The number of characters in `text`.
#[allow(clippy::cast_precision_loss)]
fn count_f32(text: &str) -> f32 {
    text.chars().count() as f32
}

/// The smallest of 1, 2 or 5 times a power of ten at least `at_least`.
fn nice(at_least: f32) -> f32 {
    if at_least <= 0.0 || !at_least.is_finite() {
        return 1.0;
    }
    let power = 10_f32.powf(at_least.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * power)
        .find(|step| *step >= at_least * 0.9999)
        .unwrap_or(power * 10.0)
}

/// The step between numbers and between small marks at `pixels_per_unit`.
fn steps(pixels_per_unit: f32) -> (f32, f32) {
    let major = nice(NUMBER_GAP / pixels_per_unit);
    let minor = [10.0, 5.0, 2.0]
        .into_iter()
        .map(|parts| major / parts)
        .find(|minor| minor * pixels_per_unit >= MARK_GAP)
        .unwrap_or(major);
    (major, minor)
}

/// How many decimals `step` needs.
fn decimals(step: f32) -> usize {
    if step >= 1.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let places = (-step.log10()).ceil().max(0.0) as usize;
    places.min(6)
}

/// A ruler of a view's own units, drawn along a canvas's edge. `origin` is the unit at the start
/// of the rect, and `pixels_per_unit` the zoom.
///
/// ```no_run
/// # use aurea::render::Rect;
/// # use aurea::ui::{Ruler, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// Ruler::horizontal(-20.0, 2.0).show(ui, Rect::new(0.0, 0.0, 800.0, 20.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct Ruler {
    origin: f32,
    pixels_per_unit: f32,
    vertical: bool,
    marker: Option<f32>,
    numbers: RulerNumbers,
}

/// How a vertical [`Ruler`] writes its numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RulerNumbers {
    /// Turned a quarter, reading from the bottom up.
    #[default]
    Turned,
    /// Upright digits, one above another.
    Stacked,
}

/// What a [`Ruler`] draws, from [`Ruler::look`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct RulerParts {
    /// The unit at the start of the rect.
    pub origin: f32,
    /// How many pixels a unit is.
    pub pixels_per_unit: f32,
    /// Whether it runs top to bottom, with its marks from the right edge.
    pub vertical: bool,
    /// The unit marked in the accent colour, such as where the pointer is.
    pub marker: Option<f32>,
    /// How a vertical ruler writes its numbers.
    pub numbers: RulerNumbers,
    /// The step between numbers and between small marks, `None` when the zoom cannot be drawn.
    pub steps: Option<(f32, f32)>,
    /// Decimal places the numbers need; `0` when no step is drawn.
    pub decimals: usize,
    /// Colour of the ground.
    pub surface: Color,
    /// Colour of the marks.
    pub mark: Color,
    /// Colour of the numbers.
    pub text: Color,
    /// Colour of the marker.
    pub accent: Color,
}

impl Ruler {
    /// A ruler running left to right, with its marks rising from its bottom edge.
    pub fn horizontal(origin: f32, pixels_per_unit: f32) -> Self {
        Self {
            origin,
            pixels_per_unit,
            vertical: false,
            marker: None,
            numbers: RulerNumbers::default(),
        }
    }

    /// A ruler running top to bottom, with its marks coming from its right edge.
    pub fn vertical(origin: f32, pixels_per_unit: f32) -> Self {
        Self {
            vertical: true,
            ..Self::horizontal(origin, pixels_per_unit)
        }
    }

    /// How a vertical ruler writes its numbers; the horizontal one ignores it.
    pub fn numbers(mut self, style: RulerNumbers) -> Self {
        self.numbers = style;
        self
    }

    /// Marks this unit in the accent colour, such as where the pointer is.
    pub fn marker(mut self, unit: Option<f32>) -> Self {
        self.marker = unit;
        self
    }

    /// Works out what the ruler would draw, without drawing: the app draws it, or
    /// [`Look::paint_default`] does. It takes no input.
    pub fn look<Id: WidgetId>(self, ui: &Ui<'_, Id>, rect: Rect) -> Look<RulerParts> {
        let p = ui.theme.palette;
        let ppu = self.pixels_per_unit;
        let steps = (ppu > 0.0 && ppu.is_finite()).then(|| steps(ppu));
        Look {
            rect,
            state: Eased {
                enabled: 1.0,
                ..Eased::default()
            },
            held_at: None,
            response: Response {
                rect,
                ..Response::default()
            },
            parts: RulerParts {
                origin: self.origin,
                pixels_per_unit: ppu,
                vertical: self.vertical,
                marker: self.marker,
                numbers: self.numbers,
                steps,
                decimals: steps.map_or(0, |(major, _)| decimals(major)),
                surface: p.surface,
                mark: p.border,
                text: p.dim,
                accent: p.accent,
            },
        }
    }

    /// Draws the ruler in `rect`.
    pub fn show<Id: WidgetId>(self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        self.look(ui, rect).paint_default(ui)
    }
}

impl Look<RulerParts> {
    /// The ruler's own look: the ground, then the marks across it.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_ground(ui)?;
        self.paint_marks(ui)
    }

    /// The ground the marks sit on.
    pub fn paint_ground<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        ui.fill(self.rect, self.parts.surface)
    }

    /// The marks, the numbers and the marker, clipped to the rect; nothing when the zoom cannot be
    /// drawn.
    pub fn paint_marks<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let parts = self.parts;
        if parts.steps.is_none() {
            return Ok(());
        }
        ui.clipped(self.rect, |ui| {
            for mark in self.marks() {
                let long = if mark.numbered { LONG } else { SHORT };
                self.tick(ui, mark.at, long, parts.mark)?;
            }
            self.each_number(ui, |ui, text, cell| self.draw_number(ui, text, cell))?;
            if let Some(unit) = parts.marker {
                let at = (unit - parts.origin) * parts.pixels_per_unit;
                self.tick(ui, at, 1.0, parts.accent)?;
            }
            Ok(())
        })
    }

    /// The marks along the ruler, from the one at or before the start.
    fn marks(&self) -> impl Iterator<Item = Mark> + use<> {
        let parts = self.parts;
        let length = if parts.vertical {
            self.rect.height
        } else {
            self.rect.width
        };
        let (major, minor) = parts.steps.unwrap_or((1.0, 1.0));
        let first = (parts.origin / minor).floor();
        let every = (major / minor).round().max(1.0);
        #[allow(clippy::cast_possible_truncation)]
        let last = if parts.steps.is_some() {
            ((length / parts.pixels_per_unit / minor).ceil() + 1.0) as i64
        } else {
            -1
        };
        #[allow(clippy::cast_precision_loss)]
        (0..=last).map(move |i| {
            let k = first + i as f32;
            let unit = k * minor;
            Mark {
                at: (unit - parts.origin) * parts.pixels_per_unit,
                unit,
                numbered: (k / every - (k / every).round()).abs() < 1e-3,
            }
        })
    }

    /// Where a mark `at` pixels along draws, snapped to the device pixels: one hairline thick.
    fn tick_rect(&self, at: f32, share: f32, scale: f32, hairline: f32) -> Rect {
        let rect = self.rect;
        let snap = |v: f32| (v * scale).round() / scale;
        if self.parts.vertical {
            let x = snap(rect.right() - rect.width * share);
            Rect::new(x, snap(rect.y + at), rect.right() - x, hairline)
        } else {
            let y = snap(rect.bottom() - rect.height * share);
            Rect::new(snap(rect.x + at), y, hairline, rect.bottom() - y)
        }
    }

    fn tick<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        at: f32,
        share: f32,
        color: Color,
    ) -> AureaResult<()> {
        let scale = ui.scale().max(1.0);
        ui.fill(self.tick_rect(at, share, scale, ui.hairline()), color)
    }

    /// Hands `each` every number with the cell it takes. On a vertical ruler a number that would
    /// run into the one before is left out.
    fn each_number<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        mut each: impl FnMut(&mut Ui<'_, Id>, &str, Rect) -> AureaResult<()>,
    ) -> AureaResult<()> {
        let parts = self.parts;
        let rect = self.rect;
        let fonts = ui.fonts();
        let mut text = String::new();
        let mut clear_from = f32::NEG_INFINITY;
        for mark in self.marks().filter(|m| m.numbered) {
            text.clear();
            let places = parts.decimals;
            let _ = write!(text, "{:.places$}", mark.unit);
            let cell = if parts.vertical {
                let along = match parts.numbers {
                    RulerNumbers::Stacked => stack_pitch(&fonts.small) * count_f32(&text),
                    _ => ui.measure(&text, &fonts.small).width,
                };
                let top = rect.y + mark.at + 1.0;
                if top < clear_from {
                    continue;
                }
                clear_from = top + along + LABEL_GAP;
                Rect::new(rect.x + 2.0, top, rect.width - 2.0, along)
            } else {
                Rect::new(
                    rect.x + mark.at + 3.0,
                    rect.y,
                    NUMBER_GAP,
                    rect.height * 0.7,
                )
            };
            each(ui, &text, cell)?;
        }
        Ok(())
    }

    fn draw_number<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        text: &str,
        cell: Rect,
    ) -> AureaResult<()> {
        let parts = self.parts;
        let font = ui.fonts().small.clone();
        if !parts.vertical {
            return ui.text(text, cell, &font, parts.text, Align::Start);
        }
        match parts.numbers {
            RulerNumbers::Stacked => {
                let pitch = stack_pitch(&font);
                let mut y = cell.y;
                let mut one = [0_u8; 4];
                for c in text.chars() {
                    let row = Rect::new(cell.x, y, cell.width, pitch);
                    ui.text(
                        c.encode_utf8(&mut one),
                        row,
                        &font,
                        parts.text,
                        Align::Center,
                    )?;
                    y += pitch;
                }
                Ok(())
            }
            _ => {
                // turned so the text's start is the cell's bottom and it reads upward
                ui.ctx.save()?;
                ui.ctx
                    .transform(Transform::translate(cell.x, cell.bottom()))?;
                ui.ctx.transform(Transform::rotate(-FRAC_PI_2))?;
                let local = Rect::new(0.0, 0.0, cell.height, cell.width);
                let drawn = ui.text(text, local, &font, parts.text, Align::Start);
                ui.ctx.restore()?;
                drawn
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::UiState;
    use crate::ui::theme::Theme;

    #[test]
    fn a_bad_zoom_draws_only_its_ground() {
        let (mut raster, mut state) = (CpuRasterizer::with_size((50, 20)), UiState::<u8>::new());
        let theme = Theme::dark();
        let mut ctx = raster.begin_frame().expect("frame");
        let mut ui = state.frame(&mut *ctx, &theme);
        for zoom in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            Ruler::vertical(0.0, zoom)
                .show(&mut ui, Rect::new(0.0, 0.0, 50.0, 20.0))
                .expect("ruler");
        }
    }
}
