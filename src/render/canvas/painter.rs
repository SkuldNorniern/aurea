//! [`Painter`]: a canvas drawn by a struct, for a window built without [`App`](crate::app::App).

use std::cell::RefCell;
use std::rc::Rc;

use crate::AureaResult;
use crate::render::DrawingContext;

/// Draws a canvas, given to [`Canvas::set_painter`](super::Canvas::set_painter).
///
/// To change what it draws from elsewhere, keep it in an `Rc<RefCell<_>>`, which is a painter
/// too, and call [`Canvas::invalidate`](super::Canvas::invalidate) after the change.
///
/// ```rust,no_run
/// use aurea::render::{Canvas, Color, DrawingContext, Painter, RendererBackend};
///
/// struct Fill(Color);
///
/// impl Painter for Fill {
///     fn paint(&mut self, ctx: &mut dyn DrawingContext) -> aurea::AureaResult<()> {
///         ctx.clear(self.0)
///     }
/// }
///
/// # fn main() -> aurea::AureaResult<()> {
/// let canvas = Canvas::new((320, 200), RendererBackend::Cpu)?;
/// canvas.set_painter(Box::new(Fill(Color::rgb(30, 30, 30))))?;
/// # Ok(())
/// # }
/// ```
pub trait Painter: 'static {
    /// Draws one frame.
    fn paint(&mut self, ctx: &mut dyn DrawingContext) -> AureaResult<()>;

    /// Whether another frame should follow this one.
    fn is_animating(&self) -> bool {
        false
    }
}

impl<P: Painter> Painter for Rc<RefCell<P>> {
    fn paint(&mut self, ctx: &mut dyn DrawingContext) -> AureaResult<()> {
        self.borrow_mut().paint(ctx)
    }

    fn is_animating(&self) -> bool {
        self.borrow().is_animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Renderer};

    struct Count(u32);

    impl Painter for Count {
        fn paint(&mut self, _: &mut dyn DrawingContext) -> AureaResult<()> {
            self.0 += 1;
            Ok(())
        }

        fn is_animating(&self) -> bool {
            self.0 < 2
        }
    }

    #[test]
    fn a_shared_painter_paints_the_one_the_app_keeps() -> AureaResult<()> {
        let kept = Rc::new(RefCell::new(Count(0)));
        let mut painter: Box<dyn Painter> = Box::new(Rc::clone(&kept));
        let mut raster = CpuRasterizer::with_size((4, 4));
        painter.paint(&mut *raster.begin_frame()?)?;
        assert!(painter.is_animating());
        painter.paint(&mut *raster.begin_frame()?)?;
        assert!(!painter.is_animating());
        assert_eq!(kept.borrow().0, 2);
        Ok(())
    }
}
