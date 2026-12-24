//! The drawing contract: what a draw callback can ask of a canvas.

use crate::effect::Effect;
use crate::text::TextLayout;
use crate::types::{Font, GpuTexture, Image, Sampling, TextMetrics, Transform};
use crate::yuv::YuvImage;
use aurea_foundation::AureaResult;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::GradientStop;
use aurea_raster::paint::gradient::LinearGradient;
use aurea_raster::paint::gradient::RadialGradient;

/// The canvas a draw callback records into.
///
/// Coordinates are logical pixels, y down. Each call adds to the frame in the order given. The
/// transform, alpha, clip, blend mode, sampling and pixel snap set by earlier calls apply to later
/// ones until [`Self::restore`].
///
/// ```
/// use aurea_render::{Color, CpuRasterizer, DrawingContext, Paint, Point, Rect};
///
/// fn card(ctx: &mut dyn DrawingContext) -> aurea_foundation::AureaResult<()> {
///     ctx.clear(Color::rgb(20, 20, 24))?;
///     let fill = Paint::new().color(Color::rgb(60, 120, 230));
///     ctx.draw_round_rect(Rect::new(16.0, 16.0, 288.0, 80.0), 12.0, &fill)?;
///     let ink = Paint::new().color(Color::rgb(255, 255, 255));
///     ctx.draw_text("Hello", Point::new(32.0, 64.0), &ink)
/// }
///
/// let pixels = CpuRasterizer::offscreen((320, 120), 1.0, card)?;
/// assert_eq!(&pixels.rgba[..4], &[20, 20, 24, 255]);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
///
/// Only Aurea's renderers make one, so a new draw call is never a break.
pub trait DrawingContext: sealed::Sealed {
    /// Width of the drawing area, in logical pixels.
    fn width(&self) -> u32;

    /// Height of the drawing area, in logical pixels.
    fn height(&self) -> u32;

    /// What [`Self::width`] and [`Self::height`] say from here on, for a host whose UI has less
    /// room than the surface. Nothing is clipped.
    fn set_size(&mut self, width: u32, height: u32) {
        let _ = (width, height);
    }

    /// Device pixels per logical pixel.
    fn scale_factor(&self) -> f32 {
        1.0
    }

    /// Replaces every pixel inside the clip with `color`, the whole canvas without one. Opacity and
    /// blend mode do not apply.
    fn clear(&mut self, color: Color) -> AureaResult<()>;

    /// Fills or strokes `rect`, as the paint's style says.
    fn draw_rect(&mut self, rect: Rect, paint: &Paint) -> AureaResult<()>;

    /// Fills or strokes `rect` with corners of `radius`. A radius past half the shorter side is
    /// cut to it.
    fn draw_round_rect(&mut self, rect: Rect, radius: f32, paint: &Paint) -> AureaResult<()> {
        self.draw_path(&Path::rounded_rect(rect, radius), paint)
    }

    /// Fills or strokes a circle at `center`.
    fn draw_circle(&mut self, center: Point, radius: f32, paint: &Paint) -> AureaResult<()>;

    /// A soft shadow: `rect` with corner `radius`, blurred by a Gaussian of sigma `blur`.
    fn draw_shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) -> AureaResult<()> {
        let _ = blur;
        self.draw_round_rect(rect, radius, &Paint::new().color(color))
    }

    /// A soft shadow of any `path`: its fill moved by `offset`, blurred by a Gaussian of sigma
    /// `blur` (logical pixels, 0 for a hard edge), in `color`. Draws the shadow only, not the
    /// path. A renderer that cannot blur draws the hard fill.
    fn draw_shadow_path(
        &mut self,
        path: &Path,
        offset: Point,
        blur: f32,
        color: Color,
    ) -> AureaResult<()> {
        let _ = blur;
        self.draw_path(&offset_path(path, offset), &Paint::new().color(color))
    }

    /// Draws `text` in the default font, 16 logical pixels, with its start on the baseline at
    /// `position`. For another font use [`Self::draw_text_with_font`].
    fn draw_text(&mut self, text: &str, position: Point, paint: &Paint) -> AureaResult<()>;

    /// Draw a line between two points. A line has no area, so it is always stroked, whatever the
    /// paint's style.
    fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, paint: &Paint) -> AureaResult<()> {
        let mut path = Path::new();
        path.commands.push(PathCommand::MoveTo(Point::new(x1, y1)));
        path.commands.push(PathCommand::LineTo(Point::new(x2, y2)));
        self.draw_path(&path, &paint.clone().style(PaintStyle::Stroke))
    }

    /// Fills or strokes `path`, as the paint's style says.
    fn draw_path(&mut self, path: &Path, paint: &Paint) -> AureaResult<()>;

    /// Fills one upright bar `width` wide per entry of `spans`, left to right from `x`. Each span
    /// is `(top, bottom)`. For a waveform's min and max per column, without building a path.
    fn draw_columns(
        &mut self,
        x: f32,
        width: f32,
        spans: &[(f32, f32)],
        color: Color,
    ) -> AureaResult<()> {
        let paint = Paint::new().color(color);
        let mut left = x;
        for (top, bottom) in spans {
            self.draw_rect(Rect::new(left, *top, width, bottom - top), &paint)?;
            left += width;
        }
        Ok(())
    }

    /// Draws `image` at its own size, top left at `position`.
    fn draw_image(&mut self, image: &Image, position: Point) -> AureaResult<()>;

    /// Draws all of `image` scaled to fill `dest`.
    fn draw_image_rect(&mut self, image: &Image, dest: Rect) -> AureaResult<()>;

    /// Draws `src`, a rect in image pixels, scaled to fill `dest`.
    fn draw_image_region(&mut self, image: &Image, src: Rect, dest: Rect) -> AureaResult<()>;

    /// Draws all of `image` scaled to fill `dest`, always with [`Sampling::Smooth`].
    fn draw_yuv(&mut self, image: &YuvImage, dest: Rect) -> AureaResult<()> {
        self.draw_image_rect(&image.image()?, dest)
    }

    /// Sets how the image and texture draws that follow are filtered. Restored by `restore`.
    fn set_sampling(&mut self, sampling: Sampling) -> AureaResult<()>;

    /// Snaps rects, round rects, clip rects and horizontal or vertical lines (a `draw_line`, or a
    /// stroked two-point `draw_path`) drawn next to whole device pixels. Each edge rounds on its
    /// own, so touching rects stay touching. Only while the transform is the identity or a
    /// translate by whole device pixels; under any other it does nothing. Other paths are not
    /// snapped. Restored by `restore`.
    fn set_pixel_snap(&mut self, snap: bool) -> AureaResult<()> {
        let _ = snap;
        Ok(())
    }

    /// Draws `src` of an app-made GPU texture, in UV (0 to 1), scaled to fill `dest`. Drawn in
    /// order with everything else.
    fn draw_texture(&mut self, texture: GpuTexture, src: Rect, dest: Rect) -> AureaResult<()>;

    /// Draws `text` in `font`, start on the baseline at `position`.
    fn draw_text_with_font(
        &mut self,
        text: &str,
        position: Point,
        font: &Font,
        paint: &Paint,
    ) -> AureaResult<()>;

    /// Draws one line of text. `rtl` sets its direction: `Some(true)` right to left, `Some(false)`
    /// left to right, `None` finds it from the text. Pass the paragraph's direction so a wrapped
    /// line keeps the paragraph's order.
    fn draw_text_directed(
        &mut self,
        text: &str,
        position: Point,
        font: &Font,
        paint: &Paint,
        rtl: Option<bool>,
    ) -> AureaResult<()> {
        let _ = rtl;
        self.draw_text_with_font(text, position, font, paint)
    }

    /// As [`Self::draw_text_directed`], with `spacing` after each cluster but the last, as a layout
    /// with that `letter_spacing` places its glyphs. Renderers that do not track draw it unspaced.
    fn draw_text_tracked(
        &mut self,
        text: &str,
        position: Point,
        font: &Font,
        paint: &Paint,
        rtl: Option<bool>,
        spacing: f32,
    ) -> AureaResult<()> {
        let _ = spacing;
        self.draw_text_directed(text, position, font, paint, rtl)
    }

    /// Draws every line of `layout`, which was laid out in `font`, with its top left at `origin`.
    /// A layout from `layout_runs` draws in the fonts of its runs, and `font` is not used.
    fn draw_text_layout(
        &mut self,
        layout: &TextLayout,
        origin: Point,
        font: &Font,
        paint: &Paint,
    ) -> AureaResult<()> {
        for line in &layout.lines {
            for piece in &line.pieces {
                let Some(face) = layout.fonts.get(piece.font) else {
                    continue;
                };
                let at = if layout.vertical {
                    let inset = (line.height - face.size) / 2.0;
                    Point::new(
                        origin.x + line.x + inset,
                        origin.y + line.top + piece.offset,
                    )
                } else {
                    Point::new(origin.x + line.x + piece.offset, origin.y + line.baseline)
                };
                let text = &layout.text[piece.range.clone()];
                let spacing = layout.letter_spacing;
                self.draw_text_tracked(text, at, face, paint, Some(piece.rtl), spacing)?;
            }
            if !line.pieces.is_empty() {
                continue;
            }
            let font = layout.fonts.first().unwrap_or(font);
            let at = if layout.vertical {
                let inset = (line.height - font.size) / 2.0;
                Point::new(origin.x + line.x + inset, origin.y + line.top)
            } else {
                Point::new(origin.x + line.x, origin.y + line.baseline)
            };
            let text = &layout.text[line.range.clone()];
            let spacing = layout.letter_spacing;
            self.draw_text_tracked(text, at, font, paint, Some(line.rtl), spacing)?;
        }
        Ok(())
    }

    /// Size of `text` in `font`, at logical size. Measured with the engine that draws it.
    fn measure_text(&mut self, text: &str, font: &Font) -> AureaResult<TextMetrics>;

    /// Saves the drawing state: transform, alpha, clip, blend mode, sampling and pixel snap. Each
    /// `save` takes one `restore`.
    fn save(&mut self) -> AureaResult<()>;

    /// Restores the state from the last `save`. Does nothing without one.
    fn restore(&mut self) -> AureaResult<()>;

    /// Adds `transform` to the current one. The latest call acts first on a point, as in canvas.
    fn transform(&mut self, transform: Transform) -> AureaResult<()>;

    /// Moves the origin by `(x, y)`, in the current coordinates.
    fn translate(&mut self, x: f32, y: f32) -> AureaResult<()> {
        self.transform(Transform::translate(x, y))
    }

    /// Scales by `(sx, sy)`.
    fn scale(&mut self, sx: f32, sy: f32) -> AureaResult<()> {
        self.transform(Transform::scale(sx, sy))
    }

    /// Rotates by `angle` radians. Positive turns clockwise on screen.
    fn rotate(&mut self, angle: f32) -> AureaResult<()> {
        self.transform(Transform::rotate(angle))
    }

    /// Narrows the clip to `rect`. Drawing outside it is dropped until `restore`.
    fn clip_rect(&mut self, rect: Rect) -> AureaResult<()>;

    /// Narrows the clip to `path`, with antialiased edges. Supporting GPU backends rasterize
    /// coverage on the device; other GPU backends use the renderer's CPU fallback. A renderer
    /// that cannot clip to a path returns an error for a non-rectangular one.
    fn clip_path(&mut self, path: &Path) -> AureaResult<()>;

    /// Sets the opacity of what is drawn next, from `0.0` (invisible) to `1.0` (opaque).
    fn set_alpha(&mut self, alpha: f32) -> AureaResult<()>;

    /// Sets the blend mode of what is drawn next.
    fn set_blend_mode(&mut self, mode: BlendMode) -> AureaResult<()>;

    /// Fills `rect` with a linear gradient.
    fn fill_linear_gradient(&mut self, gradient: &LinearGradient, rect: Rect) -> AureaResult<()>;

    /// Fills `rect` with a linear gradient from `start` to `end` over `stops`, which stay with the
    /// caller. Up to four stops cost no allocation.
    fn fill_linear_gradient_stops(
        &mut self,
        start: Point,
        end: Point,
        stops: &[GradientStop],
        rect: Rect,
    ) -> AureaResult<()> {
        self.fill_linear_gradient(&LinearGradient::new(start, end).with_stops(stops), rect)
    }

    /// Fills `path` with a linear gradient from `start` to `end` over `stops`, clipped to its
    /// outline.
    fn fill_path_linear_gradient_stops(
        &mut self,
        path: &Path,
        (start, end): (Point, Point),
        stops: &[GradientStop],
    ) -> AureaResult<()> {
        let Some(bounds) = path.bounds() else {
            return Ok(());
        };
        let bounds = self.around(bounds);
        self.save()?;
        let filled = self
            .clip_path(path)
            .and_then(|()| self.fill_linear_gradient_stops(start, end, stops, bounds));
        self.restore()?;
        filled
    }

    /// `rect` with room for the soft edge of a shape in it.
    #[doc(hidden)]
    fn around(&self, rect: Rect) -> Rect {
        rect
    }

    /// Fills `rect` with a radial gradient.
    fn fill_radial_gradient(&mut self, gradient: &RadialGradient, rect: Rect) -> AureaResult<()>;

    /// Runs `effects` on what is already drawn under `shape`: blur and tint it for glass. A
    /// backend that cannot does nothing, so the shape shows what is under it as it is.
    fn backdrop(&mut self, shape: &Path, effects: &[Effect]) -> AureaResult<()> {
        let _ = (shape, effects);
        Ok(())
    }

    /// Fills `path` with a linear gradient, clipped to its outline.
    fn fill_path_linear_gradient(
        &mut self,
        path: &Path,
        gradient: &LinearGradient,
    ) -> AureaResult<()> {
        self.fill_path_linear_gradient_stops(path, (gradient.start, gradient.end), gradient.stops())
    }

    /// Fills `path` with a radial gradient, clipped to its outline.
    fn fill_path_radial_gradient(
        &mut self,
        path: &Path,
        gradient: &RadialGradient,
    ) -> AureaResult<()> {
        let Some(bounds) = path.bounds() else {
            return Ok(());
        };
        let bounds = self.around(bounds);
        self.save()?;
        let filled = self
            .clip_path(path)
            .and_then(|()| self.fill_radial_gradient(gradient, bounds));
        self.restore()?;
        filled
    }

    /// Whether a fill of `path` covers `point`, by the path's fill rule.
    fn hit_test_path(&mut self, path: &Path, point: Point) -> AureaResult<bool>;

    /// Whether `point` is inside `rect`, edges included.
    fn hit_test_rect(&mut self, rect: Rect, point: Point) -> bool {
        point.x >= rect.x
            && point.x <= rect.x + rect.width
            && point.y >= rect.y
            && point.y <= rect.y + rect.height
    }
}

/// `path` moved by `offset`.
pub(crate) fn offset_path(path: &Path, offset: Point) -> Path {
    let by = |p: Point| Point::new(p.x + offset.x, p.y + offset.y);
    let commands = path
        .commands
        .iter()
        .map(|command| match *command {
            PathCommand::MoveTo(p) => PathCommand::MoveTo(by(p)),
            PathCommand::LineTo(p) => PathCommand::LineTo(by(p)),
            PathCommand::QuadTo(c, p) => PathCommand::QuadTo(by(c), by(p)),
            PathCommand::CubicTo(a, b, p) => PathCommand::CubicTo(by(a), by(b), by(p)),
            PathCommand::Close => PathCommand::Close,
        })
        .collect();
    Path {
        commands,
        fill_rule: path.fill_rule,
    }
}

pub(crate) mod sealed {
    /// Keeps [`DrawingContext`](super::DrawingContext) to Aurea's own contexts.
    #[allow(unnameable_types, reason = "sealed: no app implements it")]
    pub trait Sealed {}
}
