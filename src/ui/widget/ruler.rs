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
    fn the_step_follows_the_zoom() {
        for zoom in [0.1, 1.0, 10.0, 37.0, 200.0] {
            let (major, minor) = steps(zoom);
            assert!(major * zoom >= NUMBER_GAP && minor * zoom >= MARK_GAP);
            assert!(minor < major);
        }
        assert!(steps(10.0).0 < steps(1.0).0, "zooming in tightens the step");
        assert_eq!(nice(1.2), 2.0);
        assert_eq!(nice(5.0), 5.0);
        assert!((nice(0.03) - 0.05).abs() < 1e-6);
    }

    #[test]
    fn numbers_keep_the_places_their_step_needs() {
        assert_eq!(decimals(100.0), 0);
        assert_eq!(decimals(1.0), 0);
        assert_eq!(decimals(0.5), 1);
        assert_eq!(decimals(0.02), 2);
    }

    #[test]
    fn it_draws_marks_in_its_rect_and_nothing_outside() {
        let (mut raster, mut state) = (CpuRasterizer::with_size((200, 60)), UiState::<u8>::new());
        let theme = Theme::dark();
        {
            let mut ctx = raster.begin_frame().expect("frame");
            ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
            let mut ui = state.frame(&mut *ctx, &theme);
            Ruler::horizontal(-7.0, 1.5)
                .marker(Some(30.0))
                .show(&mut ui, Rect::new(0.0, 0.0, 200.0, 20.0))
                .expect("ruler");
        }
        raster.end_frame().expect("end");
        let at = |x: usize, y: usize| raster.pixels()[y * 200 + x];
        let row: Vec<u32> = (0..200).map(|x| at(x, 18)).collect();
        let surface = row.iter().copied().fold(0, u32::max);
        assert!(row.iter().any(|p| *p != row[0]), "marks show: {surface:x}");
        assert!((0..200).all(|x| at(x, 25) == 0xFF00_0000), "nothing below");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn look_paints_the_apps_ground_and_keeps_the_marks() {
        let (mut raster, mut state) = (CpuRasterizer::with_size((200, 60)), UiState::<u8>::new());
        let theme = Theme::dark();
        {
            let mut ctx = raster.begin_frame().expect("frame");
            ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
            let mut ui = state.frame(&mut *ctx, &theme);
            let ruler = Ruler::horizontal(-7.0, 1.5).look(&ui, Rect::new(0.0, 0.0, 200.0, 20.0));
            ui.fill(ruler.rect, Color::rgb(0, 200, 0)).expect("ground");
            ruler.paint_marks(&mut ui).expect("marks");
        }
        raster.end_frame().expect("end");
        let at = |x: usize, y: usize| raster.pixels()[y * 200 + x];
        // Number cells: "0" at x 13.5..69.5, "50" at x 88.5..144.5, rows 0..14. x 79 is
        // between them.
        assert_eq!(at(79, 2), 0xFF00_C800, "the app's ground, not the default");
        assert!((0..200).all(|x| at(x, 25) == 0xFF00_0000), "nothing below");
    }

    #[test]
    fn ticks_are_one_device_pixel_on_the_pixel_grid() {
        use crate::ui::harness::Harness;
        for scale in [1.0, 1.5, 2.0] {
            let mut h = Harness::<u8>::with_scale(100, 100, scale);
            h.frame(|ui| {
                let hair = ui.hairline();
                for vertical in [false, true] {
                    let ruler = if vertical {
                        Ruler::vertical(0.3, 7.3)
                    } else {
                        Ruler::horizontal(0.3, 7.3)
                    };
                    let look = ruler.look(ui, Rect::new(3.3, 4.1, 40.0, 40.0));
                    let bar = look.tick_rect(11.37, SHORT, ui.scale(), hair);
                    let (thin, along) = if vertical {
                        (bar.height, bar.y)
                    } else {
                        (bar.width, bar.x)
                    };
                    assert_eq!(thin, hair);
                    assert_eq!(thin * scale.max(1.0), 1.0);
                    let device = along * scale;
                    assert!((device - device.round()).abs() < 1e-3, "{along} at {scale}");
                }
            });
        }
    }

    #[test]
    fn stacked_numbers_are_a_digit_tall_each_and_never_overlap() {
        use crate::ui::harness::Harness;
        let mut h = Harness::<u8>::new(40, 600);
        h.frame(|ui| {
            for style in [RulerNumbers::Stacked, RulerNumbers::Turned] {
                for zoom in [0.05, 0.3, 1.0] {
                    let look = Ruler::vertical(-3000.0, zoom)
                        .numbers(style)
                        .look(ui, Rect::new(0.0, 0.0, 18.0, 600.0));
                    let pitch = stack_pitch(&ui.fonts().small);
                    let mut cells: Vec<(usize, Rect)> = Vec::new();
                    look.each_number(ui, |_, text, cell| {
                        cells.push((text.chars().count(), cell));
                        Ok(())
                    })
                    .expect("numbers");
                    look.paint_marks(ui).expect("paint");
                    assert!(cells.len() > 1, "{style:?} at {zoom}");
                    for (digits, cell) in &cells {
                        if style == RulerNumbers::Stacked {
                            assert!((cell.height - *digits as f32 * pitch).abs() < 1e-3);
                        }
                    }
                    for pair in cells.windows(2) {
                        assert!(pair[0].1.bottom() <= pair[1].1.y, "{style:?} at {zoom}");
                    }
                }
            }
        });
    }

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
