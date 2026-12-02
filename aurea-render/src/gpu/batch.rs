//! One frame's draws, split by kind into the instance arrays a backend uploads. Made from a
//! [`DisplayList`].

use crate::capabilities::GpuFeatures;
use crate::collections::HashMap;
use crate::cpu::raster::coverage;
use crate::effect::Effect;
use crate::scene::command::{DrawCommand, quad_bounds};
use crate::scene::display_list::{DisplayItem, DisplayList};
use crate::types::{GlyphMask, GpuTexture, Image, Sampling};
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_foundation::FastHasher;
use aurea_math::{ceil, floor, round};
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u8_clamped;
use aurea_raster::numeric::f32_to_u32_clamped;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::GradientStop;
use aurea_raster::paint::gradient::LinearGradient;
use aurea_raster::paint::gradient::RadialGradient;
use core::hash::{Hash, Hasher};
use core::iter;
use core::mem;

/// One solid-colour rectangle, ready to upload as a GPU instance.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct RectInstance {
    /// `[x, y, width, height]` in physical pixels.
    pub rect: [f32; 4],
    /// Straight RGBA, each channel in `0.0..=1.0`.
    pub color: [f32; 4],
}

impl RectInstance {
    fn from_rect(rect: Rect, color: Color) -> Self {
        Self {
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: [
                f32::from(color.r) / 255.0,
                f32::from(color.g) / 255.0,
                f32::from(color.b) / 255.0,
                f32::from(color.a) / 255.0,
            ],
        }
    }
}

/// One rounded box, filled or stroked: a circle, a rounded rect, a pill.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct ShapeInstance {
    /// `[x, y, width, height]` in physical pixels.
    pub rect: [f32; 4],
    /// Straight RGBA, each channel in `0.0..=1.0`.
    pub color: [f32; 4],
    /// Corner radius, stroke width, shadow blur, then 0. A shape sets the stroke width and a shadow
    /// sets the blur. The other is 0.
    pub shape: [f32; 4],
}

impl ShapeInstance {
    fn rounded(rect: Rect, radius: f32, stroke: f32, color: Color) -> Self {
        Self {
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: color_f32(color),
            shape: [radius.max(0.0), stroke.max(0.0), 0.0, 0.0],
        }
    }

    fn shadow(rect: Rect, radius: f32, blur: f32, color: Color) -> Self {
        Self {
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: color_f32(color),
            shape: [radius.max(0.0), 0.0, blur.max(0.0), 0.0],
        }
    }

    fn circle(center: Point, radius: f32, stroke: f32, color: Color) -> Self {
        let side = radius * 2.0;
        let rect = Rect::new(center.x - radius, center.y - radius, side, side);
        Self::rounded(rect, radius, stroke, color)
    }
}

/// One gradient fill over a rect, sampled from a 256-entry colour table.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientInstance {
    /// Fill area `[x, y, w, h]` in physical pixels.
    pub rect: [f32; 4],
    /// Linear: start point `x, y`. Radial: centre `x, y`, radius, then 1.0.
    pub a: [f32; 4],
    /// Linear end point `x, y`. Unused for radial.
    pub b: [f32; 4],
    /// Colour table, 256 RGBA entries.
    pub lut: Arc<[u8]>,
}

impl GradientInstance {
    fn linear(rect: Rect, grad: &LinearGradient, lut: Arc<[u8]>) -> Self {
        let (start, end) = grad.pixel_axis();
        Self {
            rect: [rect.x, rect.y, rect.width, rect.height],
            a: [start.x, start.y, 0.0, 0.0],
            b: [end.x, end.y, 0.0, 0.0],
            lut,
        }
    }

    fn radial(rect: Rect, grad: &RadialGradient, lut: Arc<[u8]>) -> Self {
        Self {
            rect: [rect.x, rect.y, rect.width, rect.height],
            a: [grad.center.x, grad.center.y, grad.radius, 1.0],
            b: [0.0, 0.0, 0.0, 0.0],
            lut,
        }
    }
}

fn color_f32(c: Color) -> [f32; 4] {
    [
        f32::from(c.r) / 255.0,
        f32::from(c.g) / 255.0,
        f32::from(c.b) / 255.0,
        f32::from(c.a) / 255.0,
    ]
}

fn gradient_lut_key(stops: &[GradientStop]) -> u64 {
    let mut hasher = FastHasher::default();
    stops.len().hash(&mut hasher);
    for stop in stops {
        stop.offset.to_bits().hash(&mut hasher);
        [stop.color.r, stop.color.g, stop.color.b, stop.color.a].hash(&mut hasher);
    }
    hasher.finish()
}

fn gradient_color_at(stops: &[GradientStop], t: f32) -> Color {
    if stops.is_empty() {
        return Color::rgba(0, 0, 0, 0);
    }
    if stops.len() == 1 {
        return stops[0].color;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0].offset, pair[1].offset);
        if t >= a && t <= b {
            let s = if (b - a).abs() < 1e-6 {
                1.0
            } else {
                (t - a) / (b - a)
            };
            let lerp = |a: u8, b: u8| {
                f32_to_u8_clamped(round(f32::from(a) + (f32::from(b) - f32::from(a)) * s))
            };
            let (c0, c1) = (pair[0].color, pair[1].color);
            return Color::rgba(
                lerp(c0.r, c1.r),
                lerp(c0.g, c1.g),
                lerp(c0.b, c1.b),
                lerp(c0.a, c1.a),
            );
        }
    }
    if t <= stops[0].offset {
        stops[0].color
    } else {
        stops.last().expect("non-empty gradient stops").color
    }
}

fn build_gradient_lut(stops: &[GradientStop]) -> Arc<[u8]> {
    let mut lut = Vec::with_capacity(256 * 4);
    for i in 0..256 {
        let color = gradient_color_at(stops, i as f32 / 255.0);
        lut.extend_from_slice(&[color.r, color.g, color.b, color.a]);
    }
    lut.into()
}

/// An image to draw. `dest` is where it goes in physical pixels, `src` the part of the source
/// it shows, in source pixels. `tint` multiplies into the pixels.
#[derive(Debug, Clone)]
pub struct ImageDraw {
    /// Pixels or a texture.
    pub source: ImageSource,
    /// Destination rect in physical pixels. For a quad, the quad's bounds.
    pub dest: Rect,
    /// Source rect, in source pixels.
    pub src: Rect,
    /// Straight-RGBA tint, multiplied into the pixels.
    pub tint: Color,
    /// Resampling filter.
    pub sampling: Sampling,
    /// For a quad: origin, then the right and bottom corners, in physical pixels.
    pub quad: Option<[Point; 3]>,
}

/// Where an image draw's pixels come from.
#[derive(Debug, Clone)]
pub enum ImageSource {
    /// CPU pixels. The renderer uploads and caches them.
    Pixels(Image),
    /// A texture the app made on the device.
    Texture(GpuTexture),
}

impl ImageSource {
    /// Width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Pixels(image) => (image.width, image.height),
            Self::Texture(texture) => (texture.width, texture.height),
        }
    }
}

/// A text run to draw: its coverage mask, where it goes and its colour.
#[derive(Debug, Clone)]
pub struct TextDraw {
    /// Coverage as RGBA bytes. Alpha is the largest of the three subpixel channels.
    pub mask: Arc<[u8]>,
    /// Destination rect in physical pixels.
    pub rect: Rect,
    /// Text colour.
    pub color: Color,
}

const MAX_PATH_PIXELS: u64 = 4096 * 4096;

fn drawable_alpha(item: &DisplayItem) -> Option<f32> {
    let alpha = item.opacity.clamp(0.0, 1.0);
    if alpha <= 0.0 { None } else { Some(alpha) }
}

fn needs_of(item: &DisplayItem) -> GpuFeatures {
    if matches!(item.command, DrawCommand::Clear(_)) {
        return GpuFeatures::NONE;
    }
    let mut needs = match &item.command {
        DrawCommand::Clear(_) | DrawCommand::DrawRect(..) | DrawCommand::DrawColumns(..) => {
            GpuFeatures::NONE
        }
        DrawCommand::Backdrop(_, effects) => GpuFeatures {
            backdrops: true,
            custom_backdrops: effects.iter().any(|e| matches!(e, Effect::Custom(_))),
            ..GpuFeatures::NONE
        },
        DrawCommand::DrawRoundRect(..) | DrawCommand::DrawShadow(..) => GpuFeatures {
            rounded_rects: true,
            ..GpuFeatures::NONE
        },
        DrawCommand::DrawCircle(_, _, paint) => GpuFeatures {
            stroked_circles: paint.style == PaintStyle::Stroke,
            ..GpuFeatures::NONE
        },
        DrawCommand::DrawPath(..) => GpuFeatures {
            text: true,
            ..GpuFeatures::NONE
        },
        DrawCommand::DrawImageRect(..)
        | DrawCommand::DrawImageRegion(..)
        | DrawCommand::DrawImageQuad(..) => GpuFeatures {
            images: true,
            ..GpuFeatures::NONE
        },
        DrawCommand::DrawTexture(..) | DrawCommand::DrawTextureQuad(..) => GpuFeatures {
            textures: true,
            ..GpuFeatures::NONE
        },
        DrawCommand::DrawGlyphMask(..) => GpuFeatures {
            text: true,
            ..GpuFeatures::NONE
        },
        DrawCommand::FillLinearGradient(..) | DrawCommand::FillRadialGradient(..) => GpuFeatures {
            gradients: true,
            ..GpuFeatures::NONE
        },
    };
    needs.clips = item.clip.is_some();
    needs.path_clips = item.clip_paths.is_some();
    needs.blend_modes = item.blend_mode != BlendMode::Normal;
    needs
}

fn representable(item: &DisplayItem) -> bool {
    item.blend_mode == BlendMode::Normal
}

fn shape_stroke(paint: &Paint) -> Option<f32> {
    match paint.style {
        PaintStyle::Fill => Some(0.0),
        PaintStyle::Stroke if paint.stroke_width > 0.0 => Some(paint.stroke_width),
        PaintStyle::Stroke => None,
    }
}

fn on_pixel_grid(rect: Rect) -> bool {
    [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
        .iter()
        .all(|v| (v - round(*v)).abs() < 1e-3)
}

fn stroke_edges(rect: Rect, width: f32) -> [Rect; 4] {
    let half = width / 2.0;
    let (l, t) = (rect.x - half, rect.y - half);
    let (r, b) = (rect.x + rect.width - half, rect.y + rect.height - half);
    let outer_w = rect.width + width;
    let inner_h = (rect.height - width).max(0.0);
    [
        Rect::new(l, t, outer_w, width),
        Rect::new(l, b, outer_w, width),
        Rect::new(l, t + width, width, inner_h),
        Rect::new(r, t + width, width, inner_h),
    ]
}

fn fade(color: Color, factor: f32) -> Color {
    if factor >= 1.0 {
        return color;
    }
    Color::rgba(color.r, color.g, color.b, scale_u8(color.a, factor))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scale_u8(value: u8, factor: f32) -> u8 {
    round((f32::from(value) * factor).clamp(0.0, 255.0)) as u8
}

/// One draw in painter order. Each names its index in the array of its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawRef {
    /// Index into `rects`.
    Rect(u32),
    /// Index into `gradients`.
    Gradient(u32),
    /// Index into `images`.
    Image(u32),
    /// Index into `texts`.
    Text(u32),
    /// Index into `shapes`.
    Shape(u32),
    /// Index into `backdrops`.
    Backdrop(u32),
}

/// A backdrop filter over `bounds`, as steps run in order. Each step ends on 8 bit channels, as
/// on the CPU, so a clamp in the middle lands where it does there.
#[derive(Debug, Clone, PartialEq)]
pub struct BackdropDraw {
    /// The shape's bounds in physical pixels; its path comes as the draw's path clip.
    pub bounds: Rect,
    /// How far past `bounds` the steps read.
    pub reach: u32,
    /// The steps, in the order they run.
    pub steps: Vec<BackdropStep>,
}

/// One step of a [`BackdropDraw`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackdropStep {
    /// A blur: three box passes along x, then three along y, each `2 * half + 1` pixels wide.
    Blur(u32),
    /// A colour matrix: rows of `rgb' = m * rgb + offset`, channels 0 to 1, as `[r, g, b, offset]`
    /// three times.
    Colour([f32; 12]),
}

/// One colour step as a matrix: saturate around Rec. 709 grey, brightness, a tint by its alpha.
fn colour_step(effect: &Effect) -> Option<[f32; 12]> {
    match effect {
        Effect::Saturate(s) => {
            let w = [54.0 / 256.0, 183.0 / 256.0, 19.0 / 256.0];
            let mut m = [0.0; 12];
            for row in 0..3 {
                for col in 0..3 {
                    let own = if row == col { *s } else { 0.0 };
                    m[row * 4 + col] = (1.0 - s) * w[col] + own;
                }
            }
            Some(m)
        }
        Effect::Brightness(b) => Some([*b, 0.0, 0.0, 0.0, 0.0, *b, 0.0, 0.0, 0.0, 0.0, *b, 0.0]),
        Effect::Tint(c) => {
            let a = f32::from(c.a) / 255.0;
            let keep = 1.0 - a;
            let t = [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0 * a);
            Some([
                keep, 0.0, 0.0, t[0], 0.0, keep, 0.0, t[1], 0.0, 0.0, keep, t[2],
            ])
        }
        Effect::Blur(_) | Effect::Custom(_) => None,
    }
}

impl BackdropDraw {
    /// The draw for `effects` over `bounds`. Custom filters make no step. A frame with one needs
    /// `custom_backdrops`, which a backend may lack.
    pub fn new(bounds: Rect, effects: &[Effect]) -> Self {
        let reach = ceil(effects.iter().map(Effect::reach).sum::<f32>());
        let steps = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Blur(r) => {
                    let half = f32_to_u32_clamped(round(r / 3.0));
                    (half > 0).then_some(BackdropStep::Blur(half))
                }
                e => colour_step(e).map(BackdropStep::Colour),
            })
            .collect();
        Self {
            bounds,
            reach: f32_to_u32_clamped(reach),
            steps,
        }
    }
}

/// One frame's draws, lowered from a display list. Kept apart from any backend.
#[derive(Debug, Clone, Default)]
pub struct RenderBatches {
    /// Colour of the frame's `Clear`, if it has one.
    pub clear: Option<Color>,
    /// Solid-colour rectangles in submission (painter's-algorithm) order.
    pub rects: Vec<RectInstance>,
    /// LUT-sampled gradient fills in submission order.
    pub gradients: Vec<GradientInstance>,
    /// Images to blit in submission order.
    pub images: Vec<ImageDraw>,
    /// Text runs, as coverage masks, in submission order.
    pub texts: Vec<TextDraw>,
    /// Rounded boxes, circles and shadows in submission order.
    pub shapes: Vec<ShapeInstance>,
    /// Backdrops in submission order.
    pub backdrops: Vec<BackdropDraw>,
    /// Cross-kind painter order, indexing the per-kind instance arrays above.
    pub order: Vec<DrawRef>,
    /// The clip for each entry in [`Self::order`], in physical pixels.
    pub clips: Vec<Option<Rect>>,
    /// Path clips for each painter-order draw. A supporting backend rasterizes
    /// coverage on the device; other backends use the renderer's CPU fallback.
    pub path_clips: Vec<Option<Arc<[Path]>>>,
    /// Draws this frame has no form for. They are left out of it.
    pub dropped: usize,
    /// The kinds of drawing this frame uses. Checked against what a backend supports before the
    /// frame is drawn.
    pub needs: GpuFeatures,
    gradient_lut_cache: MaskCache,
    path_masks: MaskCache,
    text_mask_cache: MaskCache,
    /// Gradient stops with the item's opacity applied, reused from one gradient to the next.
    faded_stops: Vec<GradientStop>,
}

/// Cached conversions by key, each with whether the latest lowering used it.
type MaskCache = HashMap<u64, (Arc<[u8]>, bool)>;

/// Returns the cached value for `key` and marks it used by this lowering.
fn touch(cache: &mut MaskCache, key: u64) -> Option<Arc<[u8]>> {
    let (value, used) = cache.get_mut(&key)?;
    *used = true;
    Some(Arc::clone(value))
}

/// Drops the entries the latest lowering did not use, and clears the marks for the next one.
fn sweep(cache: &mut MaskCache) {
    cache.retain(|_, (_, used)| mem::take(used));
}

fn batch_index(len: usize) -> u32 {
    u32::try_from(len).expect("batch count fits in u32")
}

impl RenderBatches {
    /// Lowers a display list into new batches.
    pub fn lower(list: &DisplayList) -> Self {
        let mut batches = RenderBatches::default();
        batches.lower_into(list);
        batches
    }

    /// Drops the gradient LUT, path mask and text mask caches. The next lowering rebuilds what
    /// it draws; the batches already built keep their own references.
    pub fn trim_caches(&mut self) {
        self.gradient_lut_cache.clear();
        self.path_masks.clear();
        self.text_mask_cache.clear();
    }

    /// Frees the batch buffers and caches. Keeps only `needs`, and the next lowering rebuilds the
    /// rest.
    pub fn trim_memory(&mut self) {
        *self = Self {
            needs: self.needs,
            ..Self::default()
        };
    }

    /// Lowers a display list into these batches, reusing their buffers.
    pub fn lower_into(&mut self, list: &DisplayList) {
        self.clear = None;
        self.rects.clear();
        self.gradients.clear();
        self.images.clear();
        self.texts.clear();
        self.shapes.clear();
        self.backdrops.clear();
        self.order.clear();
        self.clips.clear();
        self.path_clips.clear();
        self.dropped = 0;
        self.needs = GpuFeatures::NONE;
        for item in list.items_since_clear() {
            self.needs = self.needs.union(needs_of(item));
            self.lower_item(item);
            self.clips.resize(self.order.len(), item.clip);
            self.path_clips
                .resize(self.order.len(), item.clip_paths.clone());
        }
        sweep(&mut self.gradient_lut_cache);
        sweep(&mut self.text_mask_cache);
        sweep(&mut self.path_masks);
    }

    fn push_rect(&mut self, rect: Rect, color: Color) {
        self.order
            .push(DrawRef::Rect(batch_index(self.rects.len())));
        self.rects.push(RectInstance::from_rect(rect, color));
    }

    fn push_shape(&mut self, shape: ShapeInstance) {
        self.order
            .push(DrawRef::Shape(batch_index(self.shapes.len())));
        self.shapes.push(shape);
    }

    fn push_gradient(&mut self, gradient: GradientInstance) {
        self.order
            .push(DrawRef::Gradient(batch_index(self.gradients.len())));
        self.gradients.push(gradient);
    }

    fn push_image(&mut self, image: ImageDraw) {
        self.order
            .push(DrawRef::Image(batch_index(self.images.len())));
        self.images.push(image);
    }

    fn push_text(&mut self, text: TextDraw) {
        self.order
            .push(DrawRef::Text(batch_index(self.texts.len())));
        self.texts.push(text);
    }

    fn lower_rect(&mut self, rect: Rect, paint: &Paint, alpha: f32) {
        let color = fade(paint.color, alpha);
        match paint.style {
            PaintStyle::Fill if on_pixel_grid(rect) => self.push_rect(rect, color),
            PaintStyle::Fill => self.push_shape(ShapeInstance::rounded(rect, 0.0, 0.0, color)),
            PaintStyle::Stroke if paint.stroke_width <= 0.0 => {}
            PaintStyle::Stroke => {
                let edges = stroke_edges(rect, paint.stroke_width);
                if edges.iter().all(|edge| on_pixel_grid(*edge)) {
                    for edge in edges {
                        self.push_rect(edge, color);
                    }
                } else {
                    let stroke = ShapeInstance::rounded(rect, 0.0, paint.stroke_width, color);
                    self.push_shape(stroke);
                }
            }
        }
    }

    fn lower_item(&mut self, item: &DisplayItem) {
        if let DrawCommand::Clear(color) = item.command {
            self.clear = Some(color);
            return;
        }
        let Some(alpha) = drawable_alpha(item) else {
            return;
        };
        if !representable(item) {
            self.dropped += 1;
            return;
        }
        match &item.command {
            DrawCommand::Clear(_) => {}
            DrawCommand::Backdrop(bounds, effects) => {
                self.order
                    .push(DrawRef::Backdrop(batch_index(self.backdrops.len())));
                self.backdrops.push(BackdropDraw::new(*bounds, effects));
            }
            DrawCommand::DrawRect(rect, paint) => self.lower_rect(*rect, paint, alpha),
            DrawCommand::DrawColumns(x, wide, spans, color) => {
                let color = fade(*color, alpha);
                for (i, (top, bottom)) in spans.iter().enumerate() {
                    let left = x + i as f32 * wide;
                    self.push_rect(Rect::new(left, *top, *wide, bottom - top), color);
                }
            }
            DrawCommand::DrawCircle(center, radius, paint) => {
                if let Some(stroke) = shape_stroke(paint) {
                    let shape =
                        ShapeInstance::circle(*center, *radius, stroke, fade(paint.color, alpha));
                    self.push_shape(shape);
                }
            }
            DrawCommand::DrawRoundRect(rect, radius, paint) => {
                if let Some(stroke) = shape_stroke(paint) {
                    let shape =
                        ShapeInstance::rounded(*rect, *radius, stroke, fade(paint.color, alpha));
                    self.push_shape(shape);
                }
            }
            DrawCommand::DrawShadow(rect, radius, blur, color) => {
                let shape = ShapeInstance::shadow(*rect, *radius, *blur, fade(*color, alpha));
                self.push_shape(shape);
            }
            DrawCommand::FillLinearGradient(grad, rect) => {
                let lut = self.faded_gradient_lut(&grad.stops, alpha);
                self.push_gradient(GradientInstance::linear(*rect, grad, lut));
            }
            DrawCommand::FillRadialGradient(grad, rect) => {
                let lut = self.faded_gradient_lut(&grad.stops, alpha);
                self.push_gradient(GradientInstance::radial(*rect, grad, lut));
            }
            DrawCommand::DrawGlyphMask(mask, origin, color) => {
                if let Some(rgba) = self.text_mask(mask) {
                    self.push_text(TextDraw {
                        mask: rgba,
                        rect: Rect::new(
                            round(origin.x),
                            round(origin.y),
                            mask.width as f32,
                            mask.height as f32,
                        ),
                        color: fade(*color, alpha),
                    });
                }
            }
            DrawCommand::DrawPath(path, paint) => self.lower_path(item, path, paint, alpha),
            command => match image_draw(command, alpha) {
                Some(image) => self.push_image(image),
                None => self.dropped += 1,
            },
        }
    }

    fn lower_path(&mut self, item: &DisplayItem, path: &Path, paint: &Paint, alpha: f32) {
        let b = item.bounds;
        let (x0, y0) = (floor(b.x), floor(b.y));
        let (x1, y1) = (ceil(b.x + b.width), ceil(b.y + b.height));
        let (w, h) = (f32_to_u32_clamped(x1 - x0), f32_to_u32_clamped(y1 - y0));
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PATH_PIXELS {
            self.dropped += 1;
            return;
        }
        let key = item.cache_key.0;
        let mask = match touch(&mut self.path_masks, key) {
            Some(mask) => mask,
            None => {
                let origin = Point::new(x0, y0);
                let Ok(mask) = coverage::of_path(path, paint, origin, (w, h)) else {
                    self.dropped += 1;
                    return;
                };
                self.path_masks.insert(key, (Arc::clone(&mask), true));
                mask
            }
        };
        self.push_text(TextDraw {
            mask,
            rect: Rect::new(x0, y0, x1 - x0, y1 - y0),
            color: fade(paint.color, alpha),
        });
    }

    /// True when there's nothing to clear and nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.clear.is_none()
            && self.rects.is_empty()
            && self.gradients.is_empty()
            && self.images.is_empty()
            && self.texts.is_empty()
            && self.shapes.is_empty()
            && self.order.is_empty()
    }

    /// The LUT for `stops` with `alpha` applied to each colour, built through a reused buffer.
    fn faded_gradient_lut(&mut self, stops: &[GradientStop], alpha: f32) -> Arc<[u8]> {
        let mut faded = mem::take(&mut self.faded_stops);
        faded.clear();
        faded.extend(stops.iter().map(|stop| GradientStop {
            color: fade(stop.color, alpha),
            ..*stop
        }));
        let lut = self.gradient_lut(&faded);
        self.faded_stops = faded;
        lut
    }

    fn gradient_lut(&mut self, stops: &[GradientStop]) -> Arc<[u8]> {
        let key = gradient_lut_key(stops);
        if let Some(lut) = touch(&mut self.gradient_lut_cache, key) {
            return lut;
        }
        let lut = build_gradient_lut(stops);
        self.gradient_lut_cache
            .insert(key, (Arc::clone(&lut), true));
        lut
    }

    fn text_mask(&mut self, mask: &GlyphMask) -> Option<Arc<[u8]>> {
        let pixel_count = (mask.width as usize).checked_mul(mask.height as usize)?;
        if mask.coverage.len() != pixel_count.checked_mul(3)? {
            return None;
        }
        let key = mask.id();
        if let Some(rgba) = touch(&mut self.text_mask_cache, key) {
            return Some(rgba);
        }
        // Allocated once as the Arc that is cached and drawn, not built in a Vec and copied.
        let mut rgba: Arc<[u8]> = Arc::from_iter(iter::repeat_n(0u8, pixel_count * 4));
        let dst = Arc::get_mut(&mut rgba).expect("a new Arc is unique");
        let (pixels, _) = mask.coverage.as_chunks::<3>();
        for (out, &[r, g, b]) in dst.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
            *out = [r, g, b, r.max(g).max(b)];
        }
        self.text_mask_cache.insert(key, (Arc::clone(&rgba), true));
        Some(rgba)
    }
}

/// Whether `data` is exactly `width` by `height` RGBA pixels.
pub(super) fn valid_rgba_image(width: u32, height: u32, data: &[u8]) -> bool {
    width > 0
        && height > 0
        && (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            == Some(data.len())
}

/// The source rect of `uv` within a texture, in its pixels.
fn texture_src(texture: &GpuTexture, uv: Rect) -> Rect {
    let (w, h) = (texture.width as f32, texture.height as f32);
    Rect::new(uv.x * w, uv.y * h, uv.width * w, uv.height * h)
}

/// The image draw a display command makes, or `None` when it is not an image command or its
/// pixels or texture are unusable.
fn image_draw(command: &DrawCommand, alpha: f32) -> Option<ImageDraw> {
    let tint = fade(Color::rgb(255, 255, 255), alpha);
    let draw = match command {
        DrawCommand::DrawImageRect(image, dest, sampling)
            if valid_rgba_image(image.width, image.height, &image.data) =>
        {
            ImageDraw {
                source: ImageSource::Pixels(image.clone()),
                dest: *dest,
                src: Rect::new(0.0, 0.0, image.width as f32, image.height as f32),
                tint,
                sampling: *sampling,
                quad: None,
            }
        }
        DrawCommand::DrawImageRegion(image, src, dest, sampling)
            if valid_rgba_image(image.width, image.height, &image.data) =>
        {
            ImageDraw {
                source: ImageSource::Pixels(image.clone()),
                dest: *dest,
                src: *src,
                tint,
                sampling: *sampling,
                quad: None,
            }
        }
        DrawCommand::DrawImageQuad(image, src, quad, sampling)
            if valid_rgba_image(image.width, image.height, &image.data) =>
        {
            ImageDraw {
                source: ImageSource::Pixels(image.clone()),
                dest: quad_bounds(quad),
                src: *src,
                tint,
                sampling: *sampling,
                quad: Some(*quad),
            }
        }
        DrawCommand::DrawTexture(texture, uv, dest, sampling)
            if texture.width > 0 && texture.height > 0 =>
        {
            ImageDraw {
                source: ImageSource::Texture(*texture),
                dest: *dest,
                src: texture_src(texture, *uv),
                tint,
                sampling: *sampling,
                quad: None,
            }
        }
        DrawCommand::DrawTextureQuad(texture, uv, quad, sampling)
            if texture.width > 0 && texture.height > 0 =>
        {
            ImageDraw {
                source: ImageSource::Texture(*texture),
                dest: quad_bounds(quad),
                src: texture_src(texture, *uv),
                tint,
                sampling: *sampling,
                quad: Some(*quad),
            }
        }
        _ => return None,
    };
    Some(draw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "zengpu")]
    use zengpu::TextureHandle;

    #[test]
    fn lowering_records_what_the_frame_needs() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 4.0, 4.0),
            Paint::new(),
        )));
        assert!(RenderBatches::lower(&list).needs.is_empty());
        list.push(item(DrawCommand::DrawRoundRect(
            Rect::new(0.0, 0.0, 4.0, 4.0),
            2.0,
            Paint::new(),
        )));
        let needs = RenderBatches::lower(&list).needs;
        assert!(needs.rounded_rects && !needs.paths && !needs.images);
    }
    use crate::scene::command::DrawCommand;
    use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem};
    use aurea_raster::geometry::path::Path;
    use aurea_raster::geometry::path::PathCommand;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::BlendMode;
    use aurea_raster::paint::Paint;

    #[test]
    fn backdrop_steps_keep_their_order_and_skip_nothing_blurs() {
        let draw = BackdropDraw::new(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            &[
                Effect::Brightness(0.5),
                Effect::Blur(9.0),
                Effect::Blur(1.0),
                Effect::Tint(Color::rgba(255, 0, 0, 255)),
            ],
        );
        assert_eq!(draw.steps.len(), 3, "a blur under a pixel has no pass");
        assert!(matches!(draw.steps[0], BackdropStep::Colour(m) if m[0] == 0.5));
        assert_eq!(draw.steps[1], BackdropStep::Blur(3));
        let BackdropStep::Colour(tint) = draw.steps[2] else {
            panic!("tint is a colour step");
        };
        assert_eq!(
            (tint[0], tint[3], tint[7]),
            (0.0, 1.0, 0.0),
            "full red over all"
        );
        assert_eq!(draw.reach, 9, "the blur under a pixel reads nothing");
    }

    fn item(command: DrawCommand) -> DisplayItem {
        DisplayItem::new(
            DisplayIndex(0),
            CacheKey::from_hash(0),
            Rect::new(0.0, 0.0, 0.0, 0.0),
            false,
            BlendMode::Normal,
            command,
        )
    }

    #[test]
    fn clear_sets_color() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::Clear(Color::rgb(10, 20, 30))));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.clear, Some(Color::rgb(10, 20, 30)));
        assert!(b.rects.is_empty());
    }

    #[test]
    fn fill_rect_is_collected() {
        let mut list = DisplayList::new();
        let paint = Paint::new().color(Color::rgb(255, 0, 0));
        list.push(item(DrawCommand::DrawRect(
            Rect::new(1.0, 2.0, 3.0, 4.0),
            paint,
        )));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.rects.len(), 1);
        assert_eq!(b.rects[0].rect, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(b.rects[0].color, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_stroke_with_no_width_draws_nothing() {
        let mut list = DisplayList::new();
        let paint = Paint::new().style(PaintStyle::Stroke).stroke_width(0.0);
        list.push(item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 8.0, 8.0),
            paint,
        )));
        let b = RenderBatches::lower(&list);
        assert!(b.rects.is_empty());
    }

    #[test]
    fn fill_circle_is_collected() {
        use aurea_raster::geometry::point::Point;
        let mut list = DisplayList::new();
        let paint = Paint::new().color(Color::rgb(0, 128, 255));
        list.push(item(DrawCommand::DrawCircle(
            Point::new(10.0, 20.0),
            5.0,
            paint,
        )));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.shapes.len(), 1);
        assert_eq!(b.shapes[0].rect, [5.0, 15.0, 10.0, 10.0]);
        assert_eq!(
            b.shapes[0].shape,
            [5.0, 0.0, 0.0, 0.0],
            "a fill, round all over"
        );
        assert!(b.rects.is_empty());
    }

    #[test]
    fn stroked_shapes_carry_their_width() {
        use aurea_raster::geometry::point::Point;
        let mut list = DisplayList::new();
        let ring = Paint::new().style(PaintStyle::Stroke).stroke_width(2.0);
        list.push(item(DrawCommand::DrawCircle(
            Point::new(0.0, 0.0),
            8.0,
            ring.clone(),
        )));
        list.push(item(DrawCommand::DrawRoundRect(
            Rect::new(0.0, 0.0, 20.0, 10.0),
            4.0,
            ring,
        )));
        let none = Paint::new().style(PaintStyle::Stroke).stroke_width(0.0);
        list.push(item(DrawCommand::DrawCircle(
            Point::new(0.0, 0.0),
            8.0,
            none,
        )));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.shapes.len(), 2, "a stroke of no width draws nothing");
        assert_eq!(b.shapes[0].shape[1], 2.0);
        assert_eq!(b.shapes[1].shape, [4.0, 2.0, 0.0, 0.0]);
        assert_eq!(b.dropped, 0);
    }

    #[test]
    fn linear_gradient_is_collected() {
        use aurea_raster::paint::gradient::GradientStop;
        use aurea_raster::paint::gradient::LinearGradient;
        let mut list = DisplayList::new();
        let grad = LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(100.0, 0.0),
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::rgb(255, 0, 0),
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(0, 0, 255),
                },
            ],
        };
        list.push(item(DrawCommand::FillLinearGradient(
            grad,
            Rect::new(0.0, 0.0, 100.0, 50.0),
        )));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.gradients.len(), 1);
        assert_eq!(b.gradients[0].a[3], 0.0, "linear kind flag");
        assert_eq!(&b.gradients[0].lut[..4], &[255, 0, 0, 255]);
        assert_eq!(&b.gradients[0].lut[1020..], &[0, 0, 255, 255]);
    }

    #[test]
    fn radial_gradient_carries_radius_and_kind() {
        use aurea_raster::paint::gradient::GradientStop;
        use aurea_raster::paint::gradient::RadialGradient;
        let mut list = DisplayList::new();
        let grad = RadialGradient {
            center: Point::new(50.0, 50.0),
            radius: 25.0,
            stops: vec![GradientStop {
                offset: 0.0,
                color: Color::rgb(10, 20, 30),
            }],
        };
        list.push(item(DrawCommand::FillRadialGradient(
            grad,
            Rect::new(0.0, 0.0, 100.0, 100.0),
        )));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.gradients.len(), 1);
        assert_eq!(b.gradients[0].a[2], 25.0, "radius");
        assert_eq!(b.gradients[0].a[3], 1.0, "radial kind flag");
    }

    #[test]
    fn multi_stop_gradient_lut_preserves_middle_stop() {
        let lut = build_gradient_lut(&[
            GradientStop {
                offset: 0.0,
                color: Color::rgb(255, 0, 0),
            },
            GradientStop {
                offset: 0.5,
                color: Color::rgb(0, 255, 0),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(0, 0, 255),
            },
        ]);
        let middle = 128 * 4;
        assert!(lut[middle] < 5);
        assert!(lut[middle + 1] > 250);
        assert!(lut[middle + 2] < 5);
        assert_eq!(lut[middle + 3], 255);
    }

    #[test]
    fn changing_gradients_do_not_pile_up() {
        let mut batches = RenderBatches::default();
        for frame in 0..2000u32 {
            let mut list = DisplayList::new();
            let shade = u8::try_from(frame % 256).expect("in range");
            list.push(item(DrawCommand::FillLinearGradient(
                LinearGradient {
                    start: Point::new(0.0, 0.0),
                    end: Point::new(10.0, 0.0),
                    stops: vec![
                        GradientStop {
                            offset: 0.0,
                            color: Color::rgb(shade, 0, 0),
                        },
                        GradientStop {
                            offset: 1.0,
                            color: Color::rgb(0, 0, u8::try_from(frame / 256).expect("in range")),
                        },
                    ],
                },
                Rect::new(0.0, 0.0, 10.0, 10.0),
            )));
            batches.lower_into(&list);
        }
        assert_eq!(batches.gradient_lut_cache.len(), 1, "only the live one");
    }

    #[test]
    fn repeated_lowering_reuses_gradient_lut_arc() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::FillLinearGradient(
            LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(10.0, 0.0),
                stops: vec![
                    GradientStop {
                        offset: 0.0,
                        color: Color::rgb(0, 0, 0),
                    },
                    GradientStop {
                        offset: 1.0,
                        color: Color::rgb(255, 255, 255),
                    },
                ],
            },
            Rect::new(0.0, 0.0, 10.0, 10.0),
        )));
        let mut batches = RenderBatches::default();
        batches.lower_into(&list);
        let first = Arc::downgrade(&batches.gradients[0].lut);
        batches.lower_into(&list);
        assert!(Arc::ptr_eq(
            &first.upgrade().expect("active gradient retained"),
            &batches.gradients[0].lut
        ));
        batches.lower_into(&DisplayList::new());
        assert!(first.upgrade().is_none());
        assert!(batches.gradient_lut_cache.is_empty());
    }

    #[test]
    fn full_image_is_collected() {
        let mut list = DisplayList::new();
        let image = Image::new(2, 3, vec![255; 24]);
        list.push(item(DrawCommand::DrawImageRect(
            image,
            Rect::new(10.0, 20.0, 30.0, 40.0),
            Sampling::Linear,
        )));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.images.len(), 1);
        assert_eq!(b.images[0].dest, Rect::new(10.0, 20.0, 30.0, 40.0));
        assert_eq!(b.images[0].src, Rect::new(0.0, 0.0, 2.0, 3.0));
    }

    #[test]
    fn image_region_is_collected() {
        let mut list = DisplayList::new();
        let image = Image::new(8, 8, vec![255; 256]);
        list.push(item(DrawCommand::DrawImageRegion(
            image,
            Rect::new(2.0, 3.0, 4.0, 5.0),
            Rect::new(20.0, 30.0, 40.0, 50.0),
            Sampling::Nearest,
        )));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.images.len(), 1);
        assert_eq!(b.images[0].src, Rect::new(2.0, 3.0, 4.0, 5.0));
        assert_eq!(b.images[0].dest, Rect::new(20.0, 30.0, 40.0, 50.0));
        assert_eq!(b.images[0].sampling, Sampling::Nearest);
    }

    #[test]
    fn textures_keep_their_place() {
        let mut list = DisplayList::new();
        list.push(item(red_rect(Rect::new(0.0, 0.0, 4.0, 4.0))));
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(7, 1),
            index: 7,
            generation: 1,
            width: 100,
            height: 50,
        };
        list.push(item(DrawCommand::DrawTexture(
            texture,
            Rect::new(0.5, 0.0, 0.5, 1.0),
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Sampling::Linear,
        )));
        list.push(item(red_rect(Rect::new(1.0, 1.0, 2.0, 2.0))));

        let b = RenderBatches::lower(&list);
        assert!(b.needs.textures);
        assert_eq!(
            b.order,
            [DrawRef::Rect(0), DrawRef::Image(0), DrawRef::Rect(1)]
        );
        assert!(matches!(b.images[0].source, ImageSource::Texture(t) if t == texture));
        assert_eq!(b.images[0].src, Rect::new(50.0, 0.0, 50.0, 50.0));
    }

    #[test]
    fn glyph_mask_is_converted_to_rgba_text_draw() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawGlyphMask(
            GlyphMask::new(1, 1, vec![10, 20, 30].into()),
            Point::new(4.0, 5.0),
            Color::rgb(200, 100, 50),
        )));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.texts.len(), 1);
        assert_eq!(b.texts[0].rect, Rect::new(4.0, 5.0, 1.0, 1.0));
        assert_eq!(&*b.texts[0].mask, &[10, 20, 30, 30]);
    }

    #[test]
    fn repeated_lowering_reuses_text_mask_arc() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawGlyphMask(
            GlyphMask::new(1, 1, vec![255, 255, 255].into()),
            Point::new(0.0, 0.0),
            Color::rgb(255, 255, 255),
        )));
        let mut batches = RenderBatches::default();
        batches.lower_into(&list);
        let first = Arc::downgrade(&batches.texts[0].mask);
        batches.lower_into(&list);
        assert!(Arc::ptr_eq(
            &first.upgrade().expect("active mask retained"),
            &batches.texts[0].mask
        ));
        batches.lower_into(&DisplayList::new());
        assert!(first.upgrade().is_none());
        assert!(batches.text_mask_cache.is_empty());
    }

    #[test]
    fn trim_caches_empties_the_lut_and_mask_caches() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawGlyphMask(
            GlyphMask::new(1, 1, vec![255, 255, 255].into()),
            Point::new(0.0, 0.0),
            Color::rgb(255, 255, 255),
        )));
        let mut batches = RenderBatches::default();
        batches.lower_into(&list);
        assert_eq!(batches.text_mask_cache.len(), 1);
        batches.trim_caches();
        assert!(batches.text_mask_cache.is_empty());
        assert!(batches.gradient_lut_cache.is_empty());
        assert!(batches.path_masks.is_empty());
        batches.lower_into(&list);
        assert_eq!(batches.texts.len(), 1, "the next frame rebuilds its masks");
        assert_eq!(batches.text_mask_cache.len(), 1);
    }

    #[test]
    fn fractional_glyph_origins_match_cpu_pixel_placement() {
        for origin in [Point::new(4.25, 5.75), Point::new(-0.75, -0.25)] {
            let mut list = DisplayList::new();
            list.push(item(DrawCommand::DrawGlyphMask(
                GlyphMask::new(2, 1, vec![255; 6].into()),
                origin,
                Color::rgb(0, 0, 0),
            )));
            let batches = RenderBatches::lower(&list);
            assert_eq!(
                batches.texts[0].rect,
                Rect::new(round(origin.x), round(origin.y), 2.0, 1.0)
            );
        }
    }

    #[test]
    fn changing_text_masks_release_unused_conversions() {
        let mut batches = RenderBatches::default();
        for shade in 0..=255 {
            let mut list = DisplayList::new();
            list.push(item(DrawCommand::DrawGlyphMask(
                GlyphMask::new(1, 1, vec![shade; 3].into()),
                Point::new(0.0, 0.0),
                Color::rgb(0, 0, 0),
            )));
            batches.lower_into(&list);
            assert_eq!(batches.text_mask_cache.len(), 1);
        }
    }

    #[test]
    fn malformed_glyph_mask_is_skipped() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawGlyphMask(
            GlyphMask::new(2, 1, vec![255, 255, 255].into()),
            Point::new(0.0, 0.0),
            Color::rgb(255, 255, 255),
        )));
        assert!(RenderBatches::lower(&list).texts.is_empty());
    }

    #[test]
    fn cross_kind_order_matches_display_list() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawCircle(
            Point::new(5.0, 5.0),
            3.0,
            Paint::new(),
        )));
        list.push(item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Paint::new(),
        )));
        list.push(item(DrawCommand::DrawImageRect(
            Image::new(1, 1, vec![255; 4]),
            Rect::new(0.0, 0.0, 1.0, 1.0),
            Sampling::Linear,
        )));

        let b = RenderBatches::lower(&list);
        assert_eq!(
            b.order,
            vec![DrawRef::Shape(0), DrawRef::Rect(0), DrawRef::Image(0)]
        );
    }

    #[test]
    fn clear_resets_cross_kind_order() {
        let mut list = DisplayList::new();
        list.push(item(DrawCommand::DrawCircle(
            Point::new(5.0, 5.0),
            3.0,
            Paint::new(),
        )));
        list.push(item(DrawCommand::Clear(Color::rgb(0, 0, 0))));
        list.push(item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Paint::new(),
        )));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.order, vec![DrawRef::Rect(0)]);
    }

    #[test]
    fn clear_after_rects_wipes_them() {
        let mut list = DisplayList::new();
        let paint = Paint::new().color(Color::rgb(0, 255, 0));
        list.push(item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 4.0, 4.0),
            paint,
        )));
        list.push(item(DrawCommand::Clear(Color::rgb(0, 0, 0))));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.clear, Some(Color::rgb(0, 0, 0)));
        assert!(
            b.rects.is_empty(),
            "clear must discard rects drawn before it"
        );
    }

    #[test]
    fn clear_discards_erased_requirements_and_ignores_drawing_state() {
        let mut list = DisplayList::new();
        let mut erased = item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 4.0, 4.0),
            Paint::new(),
        ));
        erased.blend_mode = BlendMode::Multiply;
        list.push(erased);
        let mut clear = item(DrawCommand::Clear(Color::rgba(10, 20, 30, 0)));
        clear.opacity = 0.0;
        clear.blend_mode = BlendMode::Multiply;
        clear.clip = Some(Rect::new(0.0, 0.0, 1.0, 1.0));
        list.push(clear);
        let batches = RenderBatches::lower(&list);
        assert_eq!(batches.clear, Some(Color::rgba(10, 20, 30, 0)));
        assert_eq!(batches.dropped, 0);
        assert_eq!(batches.needs, GpuFeatures::NONE);
        assert!(batches.order.is_empty());

        list.clear();
        list.push(item(DrawCommand::DrawRect(
            Rect::new(0.0, 0.0, 4.0, 4.0),
            Paint::new(),
        )));
        let batches = RenderBatches::lower(&list);
        assert_eq!(batches.clear, None);
        assert_eq!(batches.rects.len(), 1);
    }

    #[test]
    fn a_stroked_rect_becomes_four_edges() {
        let mut list = DisplayList::new();
        let paint = Paint::new()
            .color(Color::rgb(255, 0, 0))
            .style(PaintStyle::Stroke)
            .stroke_width(2.0);
        list.push(item(DrawCommand::DrawRect(
            Rect::new(10.0, 10.0, 100.0, 50.0),
            paint,
        )));

        let b = RenderBatches::lower(&list);

        assert_eq!(b.rects.len(), 4, "one rect per edge");
        assert_eq!(b.order.len(), 4);
        assert_eq!(b.clips.len(), b.order.len(), "a clip for every draw");
    }

    #[test]
    fn the_edges_of_a_stroked_rect_do_not_overlap() {
        let edges = stroke_edges(Rect::new(10.0, 10.0, 100.0, 50.0), 2.0);
        for (i, a) in edges.iter().enumerate() {
            for b in edges.iter().skip(i + 1) {
                let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
                let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
                assert!(w <= 0.0 || h <= 0.0, "{a:?} and {b:?} overlap");
            }
        }
    }

    #[test]
    fn a_stroke_straddles_the_edge_it_outlines() {
        let edges = stroke_edges(Rect::new(10.0, 10.0, 100.0, 50.0), 4.0);
        let top = edges[0];

        assert_eq!(top.y, 8.0, "half the width above the top edge");
        assert_eq!(top.x, 8.0);
        assert_eq!(top.width, 104.0, "wide enough to carry both corners");
    }

    #[test]
    fn a_stroke_thicker_than_the_rect_has_no_sides() {
        let edges = stroke_edges(Rect::new(0.0, 0.0, 20.0, 4.0), 10.0);

        assert_eq!(edges[2].height, 0.0);
        assert_eq!(edges[3].height, 0.0);
    }

    #[test]
    fn rects_after_clear_survive() {
        let mut list = DisplayList::new();
        let paint = Paint::new().color(Color::rgb(0, 0, 255));
        list.push(item(DrawCommand::Clear(Color::rgb(0, 0, 0))));
        list.push(item(DrawCommand::DrawRect(
            Rect::new(5.0, 5.0, 2.0, 2.0),
            paint,
        )));
        let b = RenderBatches::lower(&list);
        assert_eq!(b.clear, Some(Color::rgb(0, 0, 0)));
        assert_eq!(b.rects.len(), 1);
    }

    fn placed(command: DrawCommand, bounds: Rect) -> DisplayItem {
        DisplayItem::new(
            DisplayIndex(0),
            CacheKey::from_hash(0),
            bounds,
            false,
            BlendMode::Normal,
            command,
        )
    }

    fn red_rect(bounds: Rect) -> DrawCommand {
        DrawCommand::DrawRect(bounds, Paint::new().color(Color::rgb(255, 0, 0)))
    }

    #[test]
    fn opacity_is_folded_into_the_colour() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut list = DisplayList::new();
        list.push(placed(red_rect(bounds), bounds).with_opacity(0.5));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.rects.len(), 1);
        let alpha = b.rects[0].color[3];
        assert!(
            (alpha - 0.5).abs() < 0.01,
            "expected about half alpha, got {alpha}"
        );
    }

    #[test]
    fn a_fully_transparent_item_is_dropped() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut list = DisplayList::new();
        list.push(placed(red_rect(bounds), bounds).with_opacity(0.0));

        assert!(RenderBatches::lower(&list).rects.is_empty());
    }

    #[test]
    fn opacity_reaches_gradients_and_images_too() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let gradient = LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(10.0, 0.0),
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::rgb(255, 0, 0),
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(0, 0, 255),
                },
            ],
        };

        let mut list = DisplayList::new();
        list.push(
            placed(DrawCommand::FillLinearGradient(gradient, bounds), bounds).with_opacity(0.5),
        );

        let b = RenderBatches::lower(&list);
        assert_eq!(b.gradients.len(), 1, "the gradient should still be drawn");
    }

    #[test]
    fn a_clipped_item_is_drawn_and_carries_its_clip() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let clip = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut list = DisplayList::new();
        list.push(placed(red_rect(bounds), bounds).with_clip(Some(clip)));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.rects.len(), 1, "the item should still be drawn");
        assert_eq!(b.clips, vec![Some(clip)], "with its clip alongside");
    }

    #[test]
    fn an_unclipped_item_carries_no_clip() {
        let bounds = Rect::new(10.0, 10.0, 10.0, 10.0);
        let mut list = DisplayList::new();
        list.push(placed(red_rect(bounds), bounds));

        assert_eq!(RenderBatches::lower(&list).clips, vec![None]);
    }

    #[test]
    fn a_path_becomes_a_cached_coverage_mask() {
        let mut path = Path::new();
        path.commands.extend_from_slice(&[
            PathCommand::MoveTo(Point::new(2.0, 2.0)),
            PathCommand::LineTo(Point::new(8.0, 2.0)),
            PathCommand::LineTo(Point::new(8.0, 8.0)),
            PathCommand::LineTo(Point::new(2.0, 8.0)),
            PathCommand::Close,
        ]);
        let bounds = Rect::new(2.0, 2.0, 6.0, 6.0);
        let mut list = DisplayList::new();
        list.push(placed(
            DrawCommand::DrawPath(path, Paint::new().color(Color::rgb(0, 128, 255))),
            bounds,
        ));
        let mut batches = RenderBatches::default();
        batches.lower_into(&list);
        assert_eq!(batches.dropped, 0);
        assert_eq!(batches.order, vec![DrawRef::Text(0)]);
        let first = Arc::clone(&batches.texts[0].mask);
        assert_eq!(batches.texts[0].rect, bounds);
        let at = (3 * 6 + 3) * 4;
        assert_eq!(&first[at..at + 4], &[255, 255, 255, 255]);
        batches.lower_into(&list);
        assert!(
            Arc::ptr_eq(&first, &batches.texts[0].mask),
            "kept, not redrawn"
        );
        batches.lower_into(&DisplayList::new());
        assert!(batches.path_masks.is_empty(), "let go once not drawn");
    }

    #[test]
    fn every_draw_has_a_clip_entry() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let clip = Rect::new(0.0, 0.0, 5.0, 5.0);

        let mut list = DisplayList::new();
        list.push(placed(red_rect(bounds), bounds));
        list.push(placed(red_rect(bounds), bounds).with_clip(Some(clip)));
        list.push(placed(red_rect(bounds), bounds));

        let b = RenderBatches::lower(&list);
        assert_eq!(b.order.len(), b.clips.len());
        assert_eq!(b.clips, vec![None, Some(clip), None]);
    }

    #[test]
    fn draws_with_no_gpu_form_are_counted() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut list = DisplayList::new();
        list.push(placed(red_rect(bounds), bounds));
        let mut blended = placed(red_rect(bounds), bounds);
        blended.blend_mode = BlendMode::Multiply;
        list.push(blended);

        let b = RenderBatches::lower(&list);

        assert_eq!(b.dropped, 1, "the blended rect");
        assert_eq!(b.rects.len(), 1);
    }

    #[test]
    fn the_dropped_count_is_per_frame() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut blended = placed(red_rect(bounds), bounds);
        blended.blend_mode = BlendMode::Multiply;
        let mut with_blend = DisplayList::new();
        with_blend.push(blended);

        let mut batches = RenderBatches::default();
        batches.lower_into(&with_blend);
        batches.lower_into(&with_blend);

        assert_eq!(batches.dropped, 1, "one per frame, not two");

        let clean = DisplayList::new();
        batches.lower_into(&clean);
        assert_eq!(
            batches.dropped, 0,
            "a frame that drops nothing reports none"
        );
    }

    #[test]
    fn a_transparent_draw_is_not_counted_as_dropped() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut item = placed(red_rect(bounds), bounds);
        item.opacity = 0.0;

        let mut list = DisplayList::new();
        list.push(item);

        assert_eq!(RenderBatches::lower(&list).dropped, 0);
    }

    #[test]
    fn a_non_normal_blend_mode_is_skipped() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut item = placed(red_rect(bounds), bounds);
        item.blend_mode = BlendMode::Multiply;

        let mut list = DisplayList::new();
        list.push(item);

        assert!(
            RenderBatches::lower(&list).rects.is_empty(),
            "drawing it as Normal would be the wrong picture"
        );
    }
}
