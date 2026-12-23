//! A drawing kept as pixels: drawn once, then one image draw every frame after, on any canvas.

use crate::cpu::CpuRasterizer;
use crate::drawing::DrawingContext;
use crate::types::Image;
use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::geometry::size::Size;

/// What `draw` drew, at one scale. Good for art that is costly and rarely changes, such as a
/// colour ring of dozens of paths. Record it again when its content or the scale changes.
///
/// ```
/// use aurea_render::{Color, CpuRasterizer, Picture, Point};
///
/// let dot = Picture::record((40, 40), 2.0, |ctx| ctx.clear(Color::rgb(9, 9, 9)))?;
/// let pixels = CpuRasterizer::offscreen((60, 60), 2.0, |ctx| {
///     dot.draw(ctx, Point::new(10.0, 10.0))
/// })?;
/// let at = |x: usize, y: usize| (y * 120 + x) * 4;
/// assert_eq!(pixels.rgba[at(0, 0) + 3], 0);
/// assert_eq!(&pixels.rgba[at(60, 60)..at(60, 60) + 4], &[9, 9, 9, 255]);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
#[derive(Clone, Debug)]
pub struct Picture {
    image: Image,
    width: u32,
    height: u32,
    scale: f32,
}

impl Picture {
    /// Runs `draw` on a transparent canvas of `size` logical pixels at `scale`, and keeps what it
    /// drew. Fails when a side is 0 or past 16384 by 16384 device pixels in all.
    pub fn record(
        size: impl Into<Size<u32>>,
        scale: f32,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<Self> {
        let Size { width, height } = size.into();
        if width == 0 || height == 0 {
            return Err(AureaError::RenderingFailed);
        }
        let pixels = CpuRasterizer::offscreen((width, height), scale, draw)?;
        Ok(Self {
            image: Image::new((pixels.width, pixels.height), pixels.rgba),
            width,
            height,
            scale,
        })
    }

    /// The scale it was recorded at. Sharp only when drawn at that scale, at a whole device pixel.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Its size in logical pixels.
    pub fn size(&self) -> Size<u32> {
        Size::new(self.width, self.height)
    }

    /// Draws it with its top left at `at`.
    pub fn draw(&self, ctx: &mut dyn DrawingContext, at: Point) -> AureaResult<()> {
        let rect = Rect::new(at.x, at.y, self.width as f32, self.height as f32);
        ctx.draw_image_rect(&self.image, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::color::Color;

    #[test]
    fn a_picture_draws_what_was_recorded_where_it_is_asked() {
        let scene = |ctx: &mut dyn DrawingContext, x: f32| {
            let paint = Paint::new().color(Color::rgba(200, 80, 40, 180));
            ctx.draw_circle(Point::new(x + 20.0, 20.0), 14.0, &paint)
        };
        let picture = Picture::record((40, 40), 2.0, |ctx| scene(ctx, 0.0)).expect("record");
        assert_eq!(picture.size(), (40, 40));
        assert_eq!(picture.scale(), 2.0);
        let baked = CpuRasterizer::offscreen((100, 40), 2.0, |ctx| {
            picture.draw(ctx, Point::new(30.0, 0.0))
        })
        .expect("draw");
        let direct =
            CpuRasterizer::offscreen((100, 40), 2.0, |ctx| scene(ctx, 30.0)).expect("draw");
        assert_eq!((baked.width, baked.height), (direct.width, direct.height));
        let worst = baked
            .rgba
            .iter()
            .zip(&direct.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(worst <= Some(2), "{worst:?}");
    }

    #[test]
    fn an_empty_picture_is_refused() {
        assert!(Picture::record((0, 10), 1.0, |_| Ok(())).is_err());
    }
}
