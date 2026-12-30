//! The fields a colour picker is drawn from: a saturation and value square for one hue, a hue
//! strip, an alpha strip over a checkerboard, and the ring that marks the picked spot.

use crate::AureaResult;
use crate::render::{Color, GradientStop, Hsv, Point, Rect};
use crate::ui::frame::Ui;
use crate::ui::state::WidgetId;

use super::Component;

/// Light and dark squares under a see-through colour.
///
/// ```rust,no_run
/// # use aurea::ui::paint::{Checker, Component};
/// # use aurea::ui::Ui;
/// # use aurea::render::Color;
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let checker = Checker::new()
///     .light(Color::rgb(40, 40, 40))
///     .dark(Color::rgb(30, 30, 30))
///     .cell(8.0);
/// checker.paint(ui, aurea::Rect::new(0.0, 0.0, 128.0, 64.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct Checker {
    /// Light square colour.
    pub light: Color,
    /// Dark square colour.
    pub dark: Color,
    /// One square's side.
    pub cell: f32,
}

crate::ui::builders::builders!(Checker {
    light: Color,
    dark: Color,
    cell: f32,
});

impl Checker {
    /// The default checkerboard.
    pub const fn new() -> Self {
        Self {
            light: Color::rgb(255, 255, 255),
            dark: Color::rgb(204, 204, 204),
            cell: 6.0,
        }
    }
}

impl Default for Checker {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for Checker {
    // the counts are whole and at most MOST
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        ui.fill(rect, self.light)?;
        // a rect too big for its squares gets bigger ones
        const MOST: f32 = 500_000.0;
        let cell = self
            .cell
            .max(1.0)
            .max((rect.width / MOST * rect.height).sqrt())
            .max(rect.width.max(rect.height) / MOST);
        if !cell.is_finite() || rect.is_empty() {
            return Ok(());
        }
        let count = |length: f32| (length / cell).ceil() as u32;
        for row in 0..count(rect.height) {
            let y = rect.y + row as f32 * cell;
            let h = cell.min(rect.bottom() - y);
            for column in (row % 2..count(rect.width)).step_by(2) {
                let x = rect.x + column as f32 * cell;
                ui.fill(Rect::new(x, y, cell.min(rect.right() - x), h), self.dark)?;
            }
        }
        Ok(())
    }
}

/// Every saturation (left to right) and value (top to bottom) of one hue.
///
/// ```rust,no_run
/// # use aurea::ui::paint::{Component, SvField};
/// # use aurea::ui::Ui;
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let field = SvField::new(210.0);
/// field.paint(ui, aurea::Rect::new(0.0, 0.0, 200.0, 200.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct SvField {
    /// In degrees.
    pub hue: f32,
}

impl SvField {
    /// The field of `hue`, in degrees.
    pub const fn new(hue: f32) -> Self {
        Self { hue }
    }
}

impl Component for SvField {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let pure = Hsv::new(self.hue, 1.0, 1.0, 1.0).to_color();
        ui.fill(rect, pure)?;
        let white = Color::rgb(255, 255, 255);
        let black = Color::rgb(0, 0, 0);
        let across = (Point::new(rect.x, rect.y), Point::new(rect.right(), rect.y));
        let down = (
            Point::new(rect.x, rect.y),
            Point::new(rect.x, rect.bottom()),
        );
        gradient(ui, rect, across, &[white, white.with_alpha(0)])?;
        gradient(ui, rect, down, &[black.with_alpha(0), black])
    }
}

/// Hues all the way round, red at both ends.
///
/// ```rust,no_run
/// # use aurea::ui::paint::{Component, HueStrip};
/// # use aurea::ui::Ui;
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let strip = HueStrip::new(true);
/// strip.paint(ui, aurea::Rect::new(0.0, 0.0, 16.0, 200.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct HueStrip {
    /// Hue runs top to bottom, else left to right.
    pub vertical: bool,
}

impl HueStrip {
    /// A strip running top to bottom if `vertical`, else left to right.
    pub const fn new(vertical: bool) -> Self {
        Self { vertical }
    }
}

impl Component for HueStrip {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let stops: [Color; 7] = [0.0, 60.0, 120.0, 180.0, 240.0, 300.0, 360.0]
            .map(|h| Hsv::new(h, 1.0, 1.0, 1.0).to_color());
        gradient(ui, rect, ends(rect, self.vertical), &stops)
    }
}

/// `color` from clear to opaque over a checkerboard.
///
/// ```rust,no_run
/// # use aurea::render::Color;
/// # use aurea::ui::paint::{AlphaStrip, Checker, Component};
/// # use aurea::ui::Ui;
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let strip = AlphaStrip::new(Color::rgb(56, 92, 230)).vertical(false);
/// strip.paint(ui, aurea::Rect::new(0.0, 0.0, 200.0, 16.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct AlphaStrip {
    /// The colour to fade.
    pub color: Color,
    /// Background squares.
    pub checker: Checker,
    /// Opaque at the top and clear at the bottom, else clear on the left.
    pub vertical: bool,
}

impl AlphaStrip {
    /// A strip fading `color` left to right over the default checkerboard.
    pub const fn new(color: Color) -> Self {
        Self {
            color,
            checker: Checker::new(),
            vertical: false,
        }
    }
}

crate::ui::builders::builders!(AlphaStrip {
    color: Color,
    checker: Checker,
    vertical: bool,
});

impl Component for AlphaStrip {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        self.checker.paint(ui, rect)?;
        let (clear, opaque) = (self.color.with_alpha(0), self.color.with_alpha(255));
        let stops = if self.vertical {
            [opaque, clear]
        } else {
            [clear, opaque]
        };
        gradient(ui, rect, ends(rect, self.vertical), &stops)
    }
}

/// A ring round the picked spot, light inside a dark edge so it shows on any colour.
///
/// ```rust,no_run
/// # use aurea::ui::paint::{Component, PickRing};
/// # use aurea::ui::Ui;
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let ring = PickRing::new(aurea::Point::new(60.0, 40.0), 6.0);
/// ring.paint(ui, aurea::Rect::new(0.0, 0.0, 120.0, 80.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[must_use = "nothing is drawn until it is painted"]
pub struct PickRing {
    /// Centre of the ring.
    pub at: Point,
    /// Radius of the ring.
    pub radius: f32,
}

impl PickRing {
    /// A ring of `radius` round `at`.
    pub const fn new(at: Point, radius: f32) -> Self {
        Self { at, radius }
    }
}

impl Component for PickRing {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, _rect: Rect) -> AureaResult<()> {
        let r = self.radius;
        let ring = Rect::new(self.at.x - r, self.at.y - r, r * 2.0, r * 2.0);
        ui.border(ring.inset(-1.0), r + 1.0, 1.0, Color::rgba(0, 0, 0, 140))?;
        ui.border(ring, r, 2.0, Color::rgb(255, 255, 255))
    }
}

fn ends(rect: Rect, vertical: bool) -> (Point, Point) {
    let start = Point::new(rect.x, rect.y);
    if vertical {
        (start, Point::new(rect.x, rect.bottom()))
    } else {
        (start, Point::new(rect.right(), rect.y))
    }
}

fn gradient<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    (start, end): (Point, Point),
    colors: &[Color],
) -> AureaResult<()> {
    const MOST: usize = 8;
    let last = colors.len().saturating_sub(1).max(1);
    let mut stops = [GradientStop {
        offset: 0.0,
        color: Color::rgba(0, 0, 0, 0),
    }; MOST];
    let count = colors.len().min(MOST);
    for (i, (stop, &color)) in stops.iter_mut().zip(colors).enumerate() {
        *stop = GradientStop {
            offset: offset(i, last),
            color,
        };
    }
    let paint = ui.state.ramp((start, end), &stops[..count]);
    ui.ctx.draw_rect(rect, &paint)
}

#[allow(clippy::cast_precision_loss)]
fn offset(i: usize, last: usize) -> f32 {
    i as f32 / last as f32
}
