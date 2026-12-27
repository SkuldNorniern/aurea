//! A drawing context that records nothing.

use super::context::measure_text;
use crate::drawing::{DrawingContext, sealed::Sealed};
use crate::effect::Effect;
use crate::scene::hit_test::hit_test_path;
use crate::text::TextLayout;
use crate::types::{Font, GpuTexture, Image, Sampling, TextMetrics, Transform};
use crate::yuv::YuvImage;
use aurea_foundation::AureaResult;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::geometry::size::Size;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::{GradientStop, LinearGradient, RadialGradient};

/// A [`DrawingContext`] that draws and records nothing, for timing or counting what a draw
/// callback allocates on its own. Text measures as the renderers measure it.
///
/// ```
/// use aurea_render::{Color, DrawingContext, NullContext, Paint, Rect};
///
/// let mut ctx = NullContext::new((320, 240));
/// ctx.draw_rect(Rect::new(0.0, 0.0, 10.0, 10.0), &Paint::new().color(Color::rgb(1, 2, 3)))?;
/// assert_eq!(ctx.width(), 320);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
#[derive(Debug, Clone)]
pub struct NullContext {
    width: u32,
    height: u32,
    scale_factor: f32,
}

impl NullContext {
    /// A context `width` by `height` logical pixels, at scale 1.
    pub fn new(size: impl Into<Size<u32>>) -> Self {
        let Size { width, height } = size.into();
        Self {
            width,
            height,
            scale_factor: 1.0,
        }
    }

    /// The same context at `scale_factor` device pixels per logical pixel.
    #[must_use]
    pub fn with_scale_factor(mut self, scale_factor: f32) -> Self {
        self.scale_factor = scale_factor;
        self
    }
}

impl Sealed for NullContext {}

impl DrawingContext for NullContext {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn set_size(&mut self, width: u32, height: u32) {
        (self.width, self.height) = (width, height);
    }

    fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    fn clear(&mut self, _: Color) -> AureaResult<()> {
        Ok(())
    }

    fn draw_rect(&mut self, _: Rect, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_round_rect(&mut self, _: Rect, _: f32, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_circle(&mut self, _: Point, _: f32, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_shadow(&mut self, _: Rect, _: f32, _: f32, _: Color) -> AureaResult<()> {
        Ok(())
    }

    fn draw_shadow_path(&mut self, _: &Path, _: Point, _: f32, _: Color) -> AureaResult<()> {
        Ok(())
    }

    fn draw_text(&mut self, _: &str, _: Point, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_line(&mut self, _: f32, _: f32, _: f32, _: f32, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_path(&mut self, _: &Path, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_columns(&mut self, _: f32, _: f32, _: &[(f32, f32)], _: Color) -> AureaResult<()> {
        Ok(())
    }

    fn draw_image(&mut self, _: &Image, _: Point) -> AureaResult<()> {
        Ok(())
    }

    fn draw_image_rect(&mut self, _: &Image, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn draw_image_region(&mut self, _: &Image, _: Rect, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn draw_yuv(&mut self, _: &YuvImage, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn set_sampling(&mut self, _: Sampling) -> AureaResult<()> {
        Ok(())
    }

    fn draw_texture(&mut self, _: GpuTexture, _: Rect, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn draw_text_with_font(&mut self, _: &str, _: Point, _: &Font, _: &Paint) -> AureaResult<()> {
        Ok(())
    }

    fn draw_text_layout(
        &mut self,
        _: &TextLayout,
        _: Point,
        _: &Font,
        _: &Paint,
    ) -> AureaResult<()> {
        Ok(())
    }

    fn measure_text(&mut self, text: &str, font: &Font) -> AureaResult<TextMetrics> {
        measure_text(text, font)
    }

    fn save(&mut self) -> AureaResult<()> {
        Ok(())
    }

    fn restore(&mut self) -> AureaResult<()> {
        Ok(())
    }

    fn transform(&mut self, _: Transform) -> AureaResult<()> {
        Ok(())
    }

    fn clip_rect(&mut self, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn clip_path(&mut self, _: &Path) -> AureaResult<()> {
        Ok(())
    }

    fn set_alpha(&mut self, _: f32) -> AureaResult<()> {
        Ok(())
    }

    fn set_blend_mode(&mut self, _: BlendMode) -> AureaResult<()> {
        Ok(())
    }

    fn fill_linear_gradient(&mut self, _: &LinearGradient, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn fill_linear_gradient_stops(
        &mut self,
        _: Point,
        _: Point,
        _: &[GradientStop],
        _: Rect,
    ) -> AureaResult<()> {
        Ok(())
    }

    fn fill_path_linear_gradient_stops(
        &mut self,
        _: &Path,
        _: (Point, Point),
        _: &[GradientStop],
    ) -> AureaResult<()> {
        Ok(())
    }

    fn fill_radial_gradient(&mut self, _: &RadialGradient, _: Rect) -> AureaResult<()> {
        Ok(())
    }

    fn backdrop(&mut self, _: &Path, _: &[Effect]) -> AureaResult<()> {
        Ok(())
    }

    fn fill_path_linear_gradient(&mut self, _: &Path, _: &LinearGradient) -> AureaResult<()> {
        Ok(())
    }

    fn fill_path_radial_gradient(&mut self, _: &Path, _: &RadialGradient) -> AureaResult<()> {
        Ok(())
    }

    fn hit_test_path(&mut self, path: &Path, point: Point) -> AureaResult<bool> {
        Ok(hit_test_path(path, point))
    }
}
