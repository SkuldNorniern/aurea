//! Visual separator line (horizontal or vertical).

use super::native::NativeElement;
use super::traits::Element;
use crate::AureaResult;
use crate::elements::Axis;
use crate::render::{Canvas, Color, Paint, PaintStyle, Rect, RendererBackend};
use aurea_foundation::opaque_debug;

/// A 1px gray line, `length` long.
///
/// The axis is the one the line runs along: [`Axis::Row`] draws left to right,
/// [`Axis::Column`] top to bottom. A stack laid out as a column takes a `Row` divider.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{Axis, Container, Divider, Stack};
///
/// let column = Stack::new(Axis::Column)?.child(Divider::new(Axis::Row, 240)?)?;
/// # let _ = column;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct Divider {
    canvas: Canvas,
}

impl Divider {
    const THICKNESS: u32 = 1;

    /// A line along `axis`. A length below 1 becomes 1. Errors when its canvas cannot be made.
    pub fn new(axis: Axis, length: u32) -> AureaResult<Self> {
        let length = length.max(1);
        let (w, h) = match axis {
            Axis::Row => (length, Self::THICKNESS),
            Axis::Column => (Self::THICKNESS, length),
        };
        let line = line_rect(axis, w as f32, h as f32);

        let canvas = Canvas::new((w, h), RendererBackend::Cpu)?;
        let color = Color::rgb(180, 180, 180);
        canvas.set_draw_callback(move |ctx| {
            ctx.clear(Color::rgb(255, 255, 255))?;
            let paint = Paint::new().color(color).style(PaintStyle::Fill);
            ctx.draw_rect(line, &paint)?;
            Ok(())
        })?;

        Ok(Self { canvas })
    }

    /// A line left to right.
    pub fn horizontal(width: u32) -> AureaResult<Self> {
        Self::new(Axis::Row, width)
    }

    /// A line top to bottom.
    pub fn vertical(height: u32) -> AureaResult<Self> {
        Self::new(Axis::Column, height)
    }
}

/// A 1px line across the middle of a `w` by `h` box, running along `axis`.
fn line_rect(axis: Axis, w: f32, h: f32) -> Rect {
    match axis {
        Axis::Row => Rect::new(0.0, (h - 1.0) / 2.0, w, 1.0),
        Axis::Column => Rect::new((w - 1.0) / 2.0, 0.0, 1.0, h),
    }
}

impl Element for Divider {
    fn native(&self) -> &NativeElement {
        self.canvas.native()
    }
}

opaque_debug! {
    [] Divider, "Divider" { canvas }
}
