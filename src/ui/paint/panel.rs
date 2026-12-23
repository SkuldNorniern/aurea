//! A shaped surface with the layers glass and material looks are made of.

use super::{Component, Shadow};
use crate::AureaResult;
use crate::render::{Color, Corners, Effect, GradientStop, Paint, Path, Point, Rect};
use crate::ui::frame::Ui;
use crate::ui::state::WidgetId;
use crate::ui::{Shape, Tokens};

/// Most shadows a panel stacks, such as a tight one and a wide soft one.
const SHADOWS: usize = 3;

/// How a panel's face is filled.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fill {
    Solid(Color),
    /// From the first colour at the top to the second at the bottom.
    Vertical(Color, Color),
    /// From the first colour at the left to the second at the right.
    Horizontal(Color, Color),
}

/// A surface with corners of their own, a solid or gradient face, stacked shadows, a sheen down
/// from the top, a glow in from the edges and a rim. Each layer is optional; paint it with
/// [`Component::paint`].
///
/// ```rust,no_run
/// # use aurea::ui::{Component, Panel, Shadow, Ui};
/// # use aurea::render::{Color, Corners};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let white = |a: f32| Color::rgb(255, 255, 255).fade(a);
/// Panel::new()
///     .corners(Corners::all(24.0).smooth(0.6))
///     .fill_vertical(white(0.3), white(0.1))
///     .shadow(Shadow::new(Color::rgba(0, 0, 0, 70)).offset(0.0, 8.0).blur(18.0))
///     .sheen(white(0.25), 0.45)
///     .rim_vertical(1.0, white(0.6), white(0.15))
///     .paint(ui, aurea::Rect::new(20.0, 20.0, 300.0, 200.0))
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[must_use = "nothing is drawn until it is painted"]
pub struct Panel {
    fill: Option<Fill>,
    corners: Corners,
    shadows: [Option<Shadow>; SHADOWS],
    frost: Option<(f32, f32)>,
    sheen: Option<(Color, f32)>,
    glow: Option<(f32, Color)>,
    rim: Option<(f32, Fill)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self::new()
    }
}

impl Panel {
    /// A panel with no layers: square corners, nothing drawn.
    pub const fn new() -> Self {
        Self {
            fill: None,
            corners: Corners::all(0.0),
            shadows: [None; SHADOWS],
            frost: None,
            sheen: None,
            glow: None,
            rim: None,
        }
    }

    /// Every corner `radius`, circular.
    pub fn radius(mut self, radius: f32) -> Self {
        self.corners = Corners::all(radius);
        self
    }

    /// Corners of their own, smoothed or not.
    pub fn corners(mut self, corners: Corners) -> Self {
        self.corners = corners;
        self
    }

    /// A face of one colour.
    pub fn fill(mut self, color: Color) -> Self {
        self.fill = Some(Fill::Solid(color));
        self
    }

    /// A face from `top` down to `bottom`.
    pub fn fill_vertical(mut self, top: Color, bottom: Color) -> Self {
        self.fill = Some(Fill::Vertical(top, bottom));
        self
    }

    /// A face from `left` across to `right`.
    pub fn fill_horizontal(mut self, left: Color, right: Color) -> Self {
        self.fill = Some(Fill::Horizontal(left, right));
        self
    }

    /// Another shadow under it, drawn after those added before; past three, the last is replaced.
    pub fn shadow(mut self, shadow: Shadow) -> Self {
        let slot = self
            .shadows
            .iter()
            .position(Option::is_none)
            .unwrap_or(SHADOWS - 1);
        self.shadows[slot] = Some(shadow);
        self
    }

    /// Blurs what is under it by `blur` and saturates it by `saturate` (1 leaves it), as frosted
    /// glass. Backends without backdrop effects draw what is under it unchanged. For other effects
    /// call [`DrawingContext::backdrop`](crate::render::DrawingContext::backdrop).
    pub fn frost(mut self, blur: f32, saturate: f32) -> Self {
        self.frost = Some((blur.max(0.0), saturate.max(0.0)));
        self
    }

    /// A highlight `color` at the top fading out `depth` of the way down, as light on glass.
    pub fn sheen(mut self, color: Color, depth: f32) -> Self {
        self.sheen = Some((color, depth.clamp(0.0, 1.0)));
        self
    }

    /// `color` glowing in from every edge, fading out `width` inside.
    pub fn glow(mut self, width: f32, color: Color) -> Self {
        self.glow = Some((width.max(0.0), color));
        self
    }

    /// An edge `width` wide inside the outline, in one colour.
    pub fn rim(mut self, width: f32, color: Color) -> Self {
        self.rim = Some((width.max(0.0), Fill::Solid(color)));
        self
    }

    /// An edge `width` wide inside the outline, `top` along the top fading to `bottom`.
    pub fn rim_vertical(mut self, width: f32, top: Color, bottom: Color) -> Self {
        self.rim = Some((width.max(0.0), Fill::Vertical(top, bottom)));
        self
    }

    /// The shadow of `level` from `tokens`; level 0 adds none.
    pub fn elevation(self, tokens: &Tokens, level: usize) -> Self {
        let shadow = tokens.elevation(level);
        if shadow.color.a == 0 {
            self
        } else {
            self.shadow(shadow)
        }
    }

    /// Every corner the radius of `shape` from `tokens`, keeping the smoothing.
    pub fn shape(mut self, tokens: &Tokens, shape: Shape) -> Self {
        let radius = tokens.shape(shape).min(f32::MAX);
        self.corners = Corners {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
            ..self.corners
        };
        self
    }
}

fn stop(offset: f32, color: Color) -> GradientStop {
    GradientStop { offset, color }
}

/// The ends of the line and its two stops, or the colour of a solid fill.
fn gradient(rect: Rect, fill: Fill) -> Result<((Point, Point), [GradientStop; 2]), Color> {
    let (start, end, a, b) = match fill {
        Fill::Solid(color) => return Err(color),
        Fill::Vertical(a, b) => (
            Point::new(rect.x, rect.y),
            Point::new(rect.x, rect.bottom()),
            a,
            b,
        ),
        Fill::Horizontal(a, b) => (
            Point::new(rect.x, rect.y),
            Point::new(rect.right(), rect.y),
            a,
            b,
        ),
    };
    Ok(((start, end), [stop(0.0, a), stop(1.0, b)]))
}

/// Fills `path` with `fill`, a gradient spanning `rect`.
fn fill_path<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    path: &Path,
    rect: Rect,
    fill: Fill,
) -> AureaResult<()> {
    match gradient(rect, fill) {
        Ok((line, stops)) => ui.ctx.fill_path_linear_gradient_stops(path, line, &stops),
        Err(color) if color.a > 0 => ui.ctx.draw_path(path, &Paint::new().color(color)),
        Err(_) => Ok(()),
    }
}

impl Component for Panel {
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Ok(());
        }
        let c = self.corners;
        let radius = c
            .top_left
            .max(c.top_right)
            .max(c.bottom_right)
            .max(c.bottom_left);
        let radius = radius.min(rect.width / 2.0).min(rect.height / 2.0);
        for s in self.shadows.iter().flatten() {
            let under = Rect::new(rect.x + s.dx, rect.y + s.dy, rect.width, rect.height);
            ui.shadow(under.inset(-s.grow), radius + s.grow, s.blur, s.color)?;
        }
        let shape = Path::rounded(rect, c);
        if let Some((blur, saturate)) = self.frost {
            ui.ctx
                .backdrop(&shape, &[Effect::Blur(blur), Effect::Saturate(saturate)])?;
        }
        if let Some(fill) = self.fill {
            fill_path(ui, &shape, rect, fill)?;
        }
        if let Some((color, depth)) = self.sheen {
            let band = Rect::new(rect.x, rect.y, rect.width, rect.height * depth);
            fill_path(ui, &shape, band, Fill::Vertical(color, color.with_alpha(0)))?;
        }
        if let Some((width, color)) = self.glow {
            self.paint_glow(ui, &shape, rect, width, color)?;
        }
        if let Some((width, fill)) = self.rim {
            let ring = Path::rounded_ring(rect, c, width);
            fill_path(ui, &ring, rect, fill)?;
        }
        Ok(())
    }
}

impl Panel {
    /// Four bands, one in from each edge, clipped to the shape.
    fn paint_glow<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        shape: &Path,
        rect: Rect,
        width: f32,
        color: Color,
    ) -> AureaResult<()> {
        let width = width.min(rect.width / 2.0).min(rect.height / 2.0);
        if width <= 0.0 || color.a == 0 {
            return Ok(());
        }
        let clear = color.with_alpha(0);
        let bands = [
            (
                Rect::new(rect.x, rect.y, rect.width, width),
                Fill::Vertical(color, clear),
            ),
            (
                Rect::new(rect.x, rect.bottom() - width, rect.width, width),
                Fill::Vertical(clear, color),
            ),
            (
                Rect::new(rect.x, rect.y, width, rect.height),
                Fill::Horizontal(color, clear),
            ),
            (
                Rect::new(rect.right() - width, rect.y, width, rect.height),
                Fill::Horizontal(clear, color),
            ),
        ];
        ui.ctx.save()?;
        let painted = ui.ctx.clip_path(shape).and_then(|()| {
            bands
                .into_iter()
                .try_for_each(|(band, fill)| match gradient(band, fill) {
                    Ok(((start, end), stops)) => {
                        ui.ctx.fill_linear_gradient_stops(start, end, &stops, band)
                    }
                    Err(_) => Ok(()),
                })
        });
        ui.ctx.restore()?;
        painted
    }
}
