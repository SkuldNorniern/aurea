//! Records draw calls into a display list.

mod geom;
mod key;
mod sampled;
mod shadow;
pub(crate) use sampled::release as release_baked;
#[cfg(feature = "std")]
mod warm;

#[cfg(feature = "std")]
pub use warm::warm_text;

use crate::drawing::sealed::Sealed;
use crate::effect::Effect;
use crate::renderer::DrawingContext;
use crate::scene::command::DrawCommand;
use crate::scene::display_list::{DisplayIndex, DisplayItem, DisplayList};
use crate::scene::hit_test::{hit_test_path, path_bounds};
use crate::text::{
    FaceData, FaceId, FontRef, GlyphCoverage, LayoutOptions, ShapedText, Synthetic, TextLayout,
    TextRenderer, frame_begun,
};
use crate::types::*;
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_foundation::sync::LazyLock;
use aurea_foundation::{AureaError, AureaResult, FastHasher};
use aurea_math::{ceil, floor, round, sqrt};
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::{f32_to_u8_clamped, f32_to_u32_clamped, f32_to_usize_clamped};
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::LineJoin;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::RadialGradient;
use aurea_raster::paint::gradient::{GradientStop, LinearGradient};
use aurea_raster::raster::gradient::build_lut;
use aurea_raster::raster::round_rect::shadow_coverage;
use core::f32::consts::TAU;
use core::hash::Hash;
use core::ops::Range;
use geom::{
    LinearMap, axis_aligned_rect, classify, command_bounds, corners, intersect_rects, quad_path,
    rounded_distance, rule_rect, snap_clip, snap_rect, snap_rule,
};
use key::{clip_paths_hash, command_key, under_clip};

static TEXT_RENDERER: LazyLock<TextRenderer> = LazyLock::new(TextRenderer::new);
static DEFAULT_FONT: LazyLock<Font> =
    LazyLock::new(|| Font::new(DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE));
const DEFAULT_FONT_FAMILY: &str = "Sans";
const DEFAULT_FONT_SIZE: f32 = 16.0;
/// Most device pixels [`RecordingContext::draw_sampled`] bakes.
const MAX_SAMPLED: f32 = 16.0 * 1024.0 * 1024.0;
/// Largest glyph size, in device pixels, that turned text draws from a mask.
const MAX_TURNED_PX: f32 = 256.0;
const NO_TEXT: TextMetrics = TextMetrics {
    width: 0.0,
    height: 0.0,
    ascent: 0.0,
    descent: 0.0,
    advance: 0.0,
};

/// Measures `text` in `font` at logical size, with the same text engine and caches the CPU renderer
/// draws with, so what is measured is what is drawn.
///
/// ```
/// use aurea_render::Font;
/// use aurea_render::measure_text;
///
/// let font = Font::new("Sans", 16.0);
/// let size = measure_text("Hello", &font).expect("measure");
/// assert!(size.width > measure_text("Hi", &font).expect("measure").width);
/// ```
pub fn measure_text(text: &str, font: &Font) -> AureaResult<TextMetrics> {
    if text.is_empty() {
        return Ok(NO_TEXT);
    }
    TEXT_RENDERER.measure_text(text, FontRef::with_size(font, font.size))
}

/// `text` in `font` shaped as one line at logical size, by the engine that draws it: glyph ids, the
/// faces drawing them (fallbacks included), clusters and positions.
pub fn shape_text(text: &str, font: &Font) -> AureaResult<Arc<ShapedText>> {
    TEXT_RENDERER.shape(text, FontRef::with_size(font, font.size))
}

/// `text` in `font` laid out in lines by `options`, at logical size: for paragraphs, wrapping and
/// editors.
pub fn layout_text(text: &str, font: &Font, options: LayoutOptions) -> AureaResult<TextLayout> {
    TEXT_RENDERER.layout(text, FontRef::with_size(font, font.size), options)
}

/// `text` as one paragraph set in several fonts, at logical size: `runs` are byte ranges with
/// their fonts, covering the text in order on character boundaries, else an error. Lines wrap across
/// runs, and each is as tall as its tallest run. Draw it with `draw_text_layout`.
pub fn layout_runs(
    text: &str,
    runs: &[(Range<usize>, Font)],
    options: LayoutOptions,
) -> AureaResult<TextLayout> {
    let runs: Vec<_> = runs
        .iter()
        .map(|(range, font)| (range.clone(), FontRef::with_size(font, font.size)))
        .collect();
    TEXT_RENDERER.layout_runs(text, &runs, options)
}

/// A shaped glyph's outline at `size` pixels, pen at the origin on the baseline; `None` for one
/// with no outline, like a space.
pub fn glyph_outline(face: FaceId, glyph: u16, size: f32) -> AureaResult<Option<Path>> {
    TEXT_RENDERER.glyph_outline(face, glyph, size)
}

/// A shaped glyph's grayscale coverage at `size` pixels.
pub fn glyph_coverage(face: FaceId, glyph: u16, size: f32) -> AureaResult<GlyphCoverage> {
    TEXT_RENDERER.glyph_coverage(face, glyph, size)
}

/// The rows a glyph paints as visible ink at `size`: the first, down from the baseline, and how
/// many. `None` for a glyph with no ink.
pub fn glyph_ink_rows(face: FaceId, glyph: u16, size: f32) -> AureaResult<Option<(i32, u32)>> {
    TEXT_RENDERER.glyph_ink_rows(face, glyph, size)
}

/// `font`'s own metrics at its size: line gap, cap height, underline and the rest, no canvas
/// needed.
pub fn font_metrics(font: &Font) -> AureaResult<FontMetrics> {
    TEXT_RENDERER.font_metrics(FontRef::with_size(font, font.size))
}

/// Whether `font`'s own face has a glyph for `ch`, before any fallback face steps in.
pub fn font_covers(font: &Font, ch: char) -> AureaResult<bool> {
    TEXT_RENDERER.font_covers(FontRef::with_size(font, font.size), ch)
}

/// The font file behind a shaped glyph's face.
pub fn face_data(face: FaceId) -> AureaResult<Arc<FaceData>> {
    TEXT_RENDERER.face_data(face)
}

/// What a shaped glyph's face is made of that its file lacks: bold or oblique, drawn by altering
/// the outlines.
pub fn face_synthetic(face: FaceId) -> AureaResult<Synthetic> {
    TEXT_RENDERER.synthetic(face)
}

/// What `font` is drawn as that no face of its family is: set when it asks for a bold or italic
/// the family lacks. Fallback faces for characters the family lacks can differ; ask
/// [`face_synthetic`] per glyph.
pub fn font_synthetic(font: &Font) -> AureaResult<Synthetic> {
    TEXT_RENDERER.font_synthetic(FontRef::with_size(font, font.size))
}

/// Drawing state that `save` and `restore` cover.
#[derive(Clone, Copy)]
struct State {
    transform: Transform,
    opacity: f32,
    clip_rect: Option<Rect>,
    blend_mode: BlendMode,
    sampling: Sampling,
    pixel_snap: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            transform: Transform::identity(),
            opacity: 1.0,
            clip_rect: None,
            blend_mode: BlendMode::Normal,
            sampling: Sampling::Linear,
            pixel_snap: false,
        }
    }
}

/// A `save`: the state, and how many clip paths were in force.
#[derive(Clone, Copy)]
struct Saved {
    state: State,
    clip_paths: usize,
}

const INLINE_SAVES: usize = 32;

/// Saves without allocating up to `INLINE_SAVES` deep; deeper ones spill to the heap.
struct SaveStack {
    inline: [Option<Saved>; INLINE_SAVES],
    len: usize,
    spill: Vec<Saved>,
}

impl SaveStack {
    const fn new() -> Self {
        Self {
            inline: [None; INLINE_SAVES],
            len: 0,
            spill: Vec::new(),
        }
    }

    fn push(&mut self, saved: Saved) {
        match self.inline.get_mut(self.len) {
            Some(slot) => {
                *slot = Some(saved);
                self.len += 1;
            }
            None => self.spill.push(saved),
        }
    }

    fn pop(&mut self) -> Option<Saved> {
        if let Some(saved) = self.spill.pop() {
            return Some(saved);
        }
        self.len = self.len.checked_sub(1)?;
        self.inline[self.len].take()
    }
}

/// Clip paths in force, as the shared set and hash that items under them carry.
#[derive(Default)]
struct ClipPaths {
    shared: Option<Arc<[Path]>>,
    hash: u64,
}

impl ClipPaths {
    fn len(&self) -> usize {
        self.shared.as_ref().map_or(0, |set| set.len())
    }

    /// Adds `path` on top.
    fn push(&mut self, list: &mut DisplayList, path: Path) {
        let base: &[Path] = self.shared.as_deref().unwrap_or(&[]);
        let hash = clip_paths_hash(base.iter().chain(Some(&path)));
        self.shared = Some(list.clip_set(hash, base, Some(&path)));
        self.hash = hash;
        list.give_commands(path.commands);
    }

    /// Keeps only the first `len` paths.
    fn truncate(&mut self, list: &mut DisplayList, len: usize) {
        if len >= self.len() {
            return;
        }
        let Some(old) = self.shared.take() else {
            return;
        };
        let keep = &old[..len];
        self.hash = clip_paths_hash(keep);
        if len > 0 {
            self.shared = Some(list.clip_set(self.hash, keep, None));
        }
    }
}

/// Whether `t` is affine with no shear or perspective, so images can be placed as rectangles.
fn is_upright_affine(t: Transform) -> bool {
    [
        t.m11, t.m12, t.m13, t.m21, t.m22, t.m23, t.m31, t.m32, t.m33,
    ]
    .iter()
    .all(|v| v.is_finite())
        && t.m13.abs() < 1e-6
        && t.m23.abs() < 1e-6
        && (t.m33 - 1.0).abs() < 1e-6
}

fn fill_with(color: Color) -> Paint {
    Paint::new().color(color).style(PaintStyle::Fill)
}

/// Whether `command` covers every pixel of its box with opaque paint.
fn is_opaque(command: &DrawCommand) -> bool {
    match command {
        DrawCommand::Clear(color) => color.a == 255,
        DrawCommand::DrawRect(_, paint) => paint.color.a == 255 && paint.style == PaintStyle::Fill,
        DrawCommand::DrawCircle(_, _, paint) => {
            paint.color.a == 255 && paint.style == PaintStyle::Fill
        }
        DrawCommand::DrawImageRect(image, ..) => image.is_opaque(),
        // A source reaching past the image leaves its edge pixels unwritten when shrinking.
        DrawCommand::DrawImageRegion(image, src, ..) => {
            src.width > 0.0
                && src.height > 0.0
                && src.x >= 0.0
                && src.y >= 0.0
                && src.right() <= image.width as f32
                && src.bottom() <= image.height as f32
                && image.is_opaque()
        }
        _ => false,
    }
}

/// The [`DrawingContext`] renderers hand out. Each call adds an item to a [`DisplayList`], with
/// its bounds and cache key, in physical pixels. It can record into a list with no renderer.
///
/// ```compile_fail
/// use aurea_render::{CpuRasterizer, Renderer};
///
/// let mut renderer = CpuRasterizer::with_size((64, 64));
/// let ctx = renderer.begin_frame().expect("begin_frame");
/// drop(renderer);
/// let _ = ctx;
/// ```
/// ```compile_fail
/// use aurea_render::{CpuRasterizer, Renderer};
///
/// let mut renderer = CpuRasterizer::with_size((64, 64));
/// let ctx = renderer.begin_frame().expect("begin_frame");
/// renderer.end_frame().expect("end_frame");
/// let _ = ctx;
/// ```
/// ```rust
/// use aurea_render::{CpuRasterizer, Renderer};
///
/// let mut renderer = CpuRasterizer::with_size((64, 64));
/// {
///     let mut ctx = renderer.begin_frame().expect("begin_frame");
///     let _ = ctx.width();
/// }
/// renderer.end_frame().expect("end_frame");
/// ```
pub struct RecordingContext<'list> {
    display_list: &'list mut DisplayList,
    next_index: u64,
    state: State,
    saves: SaveStack,
    clips: ClipPaths,
    path_clips: bool,
    scale_factor: f32,
    interactive: Option<InteractiveId>,
    width: u32,
    height: u32,
}

impl<'list> RecordingContext<'list> {
    /// A context that appends to `display_list`. `width` and `height` are the logical size that
    /// [`DrawingContext::width`] and [`DrawingContext::height`] report. The scale factor is 1
    /// until [`Self::set_scale_factor`].
    pub fn new(display_list: &'list mut DisplayList, width: u32, height: u32) -> Self {
        frame_begun();
        Self {
            display_list,
            next_index: 0,
            state: State::default(),
            saves: SaveStack::new(),
            clips: ClipPaths::default(),
            path_clips: false,
            scale_factor: 1.0,
            interactive: None,
            width,
            height,
        }
    }

    /// Whether `clip_path` accepts any shape. Only for a renderer that applies
    /// [`DisplayItem::clip_paths`]; otherwise a non-rectangular clip is an error.
    pub fn set_path_clips(&mut self, enabled: bool) {
        self.path_clips = enabled;
    }

    /// Device pixels per logical pixel. Coordinates are scaled by it, and it goes into the cache
    /// keys.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale;
    }

    /// The ID given to shapes drawn from now on, or `None` for none. Hit testing reads it.
    // nothing public reaches a recording context
    #[allow(dead_code)]
    pub fn set_interactive_id(&mut self, id: Option<InteractiveId>) {
        self.interactive = id;
    }

    /// Draws a rectangle and marks it as interactive with the given ID.
    // nothing public reaches a recording context
    #[allow(dead_code)]
    pub fn draw_interactive_rect(
        &mut self,
        id: InteractiveId,
        rect: Rect,
        paint: &Paint,
    ) -> AureaResult<()> {
        let old = self.interactive.replace(id);
        let result = self.draw_rect(rect, paint);
        self.interactive = old;
        result
    }

    /// Draws a circle and marks it as interactive with the given ID.
    // nothing public reaches a recording context
    #[allow(dead_code)]
    pub fn draw_interactive_circle(
        &mut self,
        id: InteractiveId,
        center: Point,
        radius: f32,
        paint: &Paint,
    ) -> AureaResult<()> {
        let old = self.interactive.replace(id);
        let result = self.draw_circle(center, radius, paint);
        self.interactive = old;
        result
    }

    /// Draws a path and marks it as interactive with the given ID.
    // nothing public reaches a recording context
    #[allow(dead_code)]
    pub fn draw_interactive_path(
        &mut self,
        id: InteractiveId,
        path: &Path,
        paint: &Paint,
    ) -> AureaResult<()> {
        let old = self.interactive.replace(id);
        let result = self.draw_path(path, paint);
        self.interactive = old;
        result
    }

    /// Whether snapping is on and the transform leaves pixel edges where they are: the identity,
    /// or a translate by whole device pixels.
    fn snapping(&self) -> bool {
        let t = self.state.transform;
        let whole = |v: f32| {
            let px = v * self.scale_factor;
            (px - round(px)).abs() < 1e-3
        };
        self.state.pixel_snap
            && (t.m11 - 1.0).abs() < 1e-6
            && (t.m22 - 1.0).abs() < 1e-6
            && (t.m33 - 1.0).abs() < 1e-6
            && t.m12.abs() < 1e-6
            && t.m21.abs() < 1e-6
            && t.m13.abs() < 1e-6
            && t.m23.abs() < 1e-6
            && whole(t.m31)
            && whole(t.m32)
    }

    fn transform_is_axis_aligned(&self) -> bool {
        let t = self.state.transform;
        t.m12.abs() < 1e-6 && t.m21.abs() < 1e-6
    }

    fn ensure_image_transform(&self) -> AureaResult<()> {
        if is_upright_affine(self.state.transform) {
            Ok(())
        } else {
            Err(AureaError::unsupported("image_transform"))
        }
    }

    fn image_quad(&self, dest: Rect) -> [Point; 3] {
        [
            self.s_pt(Point::new(dest.x, dest.y)),
            self.s_pt(Point::new(dest.right(), dest.y)),
            self.s_pt(Point::new(dest.x, dest.bottom())),
        ]
    }

    fn upright_image(&self) -> bool {
        self.transform_is_axis_aligned()
            && self.state.transform.m11 >= 0.0
            && self.state.transform.m22 >= 0.0
    }

    /// Whether glyph masks can be drawn as they are: upright, scaled alike both ways and not
    /// mirrored. A stretch, a mirror or a turn carries the text as an image.
    fn upright_text(&self) -> bool {
        self.upright_similar() && self.state.transform.m11 > 0.0 && self.state.transform.m22 > 0.0
    }

    fn linear_map(&self) -> LinearMap {
        classify(self.state.transform)
    }

    /// Whether a circle or rounded rectangle can be drawn as a primitive: axis-aligned, scaled
    /// alike both ways. A stretch or shear takes the path route.
    fn upright_similar(&self) -> bool {
        self.transform_is_axis_aligned() && matches!(self.linear_map(), LinearMap::Similar(_))
    }

    /// Whether the transform turns by a multiple of a quarter turn, scaled alike both ways.
    fn quarter_turn(&self) -> bool {
        let t = self.state.transform;
        let scale = self.transform_scale();
        matches!(self.linear_map(), LinearMap::Similar(_))
            && t.m11.abs() <= 1e-4 * scale
            && t.m22.abs() <= 1e-4 * scale
    }

    fn transform_scale(&self) -> f32 {
        let t = self.state.transform;
        let det = t.m11 * t.m22 - t.m12 * t.m21;
        sqrt(det.abs())
    }

    fn s_rect(&self, r: Rect) -> Rect {
        let a = self.s_pt(Point::new(r.x, r.y));
        let b = self.s_pt(Point::new(r.x + r.width, r.y + r.height));
        Rect::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (b.x - a.x).abs(),
            (b.y - a.y).abs(),
        )
    }

    fn s_pt(&self, p: Point) -> Point {
        let t = self.state.transform.map_point(p);
        Point::new(t.x * self.scale_factor, t.y * self.scale_factor)
    }

    /// The four corners of `r` in physical pixels.
    fn s_corners(&self, r: Rect) -> [Point; 4] {
        let c = corners(r);
        [
            self.s_pt(c[0]),
            self.s_pt(c[1]),
            self.s_pt(c[2]),
            self.s_pt(c[3]),
        ]
    }

    fn s(&self, v: f32) -> f32 {
        v * self.transform_scale() * self.scale_factor
    }

    fn s_paint(&self, paint: &Paint) -> Paint {
        let mut p = paint.clone();
        let factor = self.transform_scale() * self.scale_factor;
        p.stroke_width *= factor;
        if let Some(dash) = p.dash {
            p.dash = Some(dash.scaled(factor));
        }
        p
    }

    fn s_command(&self, cmd: &PathCommand) -> PathCommand {
        match cmd {
            PathCommand::MoveTo(p) => PathCommand::MoveTo(self.s_pt(*p)),
            PathCommand::LineTo(p) => PathCommand::LineTo(self.s_pt(*p)),
            PathCommand::QuadTo(c, p) => PathCommand::QuadTo(self.s_pt(*c), self.s_pt(*p)),
            PathCommand::CubicTo(c1, c2, p) => {
                PathCommand::CubicTo(self.s_pt(*c1), self.s_pt(*c2), self.s_pt(*p))
            }
            PathCommand::Close => PathCommand::Close,
        }
    }

    /// `path` in physical pixels, reusing the display list's command storage.
    fn physical_path(&mut self, path: &Path) -> Path {
        let mut commands = self.display_list.take_commands();
        for cmd in &path.commands {
            commands.push(self.s_command(cmd));
        }
        Path {
            commands,
            fill_rule: path.fill_rule,
        }
    }

    /// Clips to `physical`, a path in device pixels.
    fn clip_physical(&mut self, physical: Path) -> AureaResult<()> {
        if let Some(rect) = axis_aligned_rect(&physical) {
            self.narrow_clip(rect);
            return Ok(());
        }
        if !self.path_clips {
            return Err(AureaError::unsupported(
                "clip_path with a non-rectangular path",
            ));
        }
        let b = path_bounds(&physical);
        let (x, y) = (floor(b.x), floor(b.y));
        let rect = Rect::new(x, y, ceil(b.x + b.width) - x, ceil(b.y + b.height) - y);
        self.clips.push(self.display_list, physical);
        self.narrow_clip(rect);
        Ok(())
    }

    /// `rect` in device pixels. Off the axes, the bounds of its turned outline, with a clip to
    /// that outline the caller restores.
    fn device_area(&mut self, rect: Rect) -> AureaResult<Rect> {
        if self.transform_is_axis_aligned() {
            return Ok(self.s_rect(rect));
        }
        let outline = quad_path(self.s_corners(rect));
        let bounds = path_bounds(&outline);
        self.clip_physical(outline)?;
        Ok(bounds)
    }

    /// Records `sample`, evaluated in local space for every device pixel of `bounds` that the
    /// clip and the surface leave, as an image drawn pixel for pixel. For what has no primitive
    /// under this transform. `what` is a hash of everything `sample` depends on but the
    /// transform, which makes a frame that repeats the call get the same image back.
    fn draw_sampled(&mut self, bounds: Rect, what: u64, sample: impl Fn(Point) -> Color) {
        let (x0, y0) = (floor(bounds.x), floor(bounds.y));
        let (x1, y1) = (
            ceil(bounds.x + bounds.width),
            ceil(bounds.y + bounds.height),
        );
        let mut area = Rect::new(x0, y0, x1 - x0, y1 - y0);
        if let Some(clip) = self.state.clip_rect {
            area = intersect_rects(area, clip);
        }
        if self.width > 0 && self.height > 0 {
            let surface = Rect::new(
                0.0,
                0.0,
                self.width as f32 * self.scale_factor,
                self.height as f32 * self.scale_factor,
            );
            area = intersect_rects(area, surface);
        }
        if !(area.width >= 1.0 && area.height >= 1.0) {
            return;
        }
        // whole pixels, so the samples sit at pixel centres whatever the clip's edges; the clip of
        // the recorded item does the cutting
        let (x0, y0) = (floor(area.x), floor(area.y));
        let area = Rect::new(
            x0,
            y0,
            ceil(area.x + area.width) - x0,
            ceil(area.y + area.height) - y0,
        );
        if area.width * area.height > MAX_SAMPLED {
            return;
        }
        let key = sampled::key(what, self.state.transform, self.scale_factor, area);
        if let Some(image) = sampled::get(key) {
            self.add_command(DrawCommand::DrawImageRect(image, area, Sampling::Nearest));
            return;
        }
        let (w, h) = (
            f32_to_u32_clamped(area.width),
            f32_to_u32_clamped(area.height),
        );
        let inverse = self.state.transform.inverse();
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        for row in 0..h {
            for col in 0..w {
                let device = Point::new(
                    (area.x + col as f32 + 0.5) / self.scale_factor,
                    (area.y + row as f32 + 0.5) / self.scale_factor,
                );
                let c = sample(inverse.map_point(device));
                data.extend_from_slice(&[c.r, c.g, c.b, c.a]);
            }
        }
        let image = Image::new(w, h, data);
        sampled::put(key, &image);
        self.add_command(DrawCommand::DrawImageRect(image, area, Sampling::Nearest));
    }

    /// Device pixels per logical pixel for turned text, with the size snapped to quarter pixels
    /// so zooming keeps hitting the mask cache. `None` when the transform has a perspective part
    /// or the glyphs would be past `MAX_TURNED_PX` or under a quarter pixel; those take
    /// outlines.
    fn turned_text_scale(&self, font: &Font) -> Option<f32> {
        if !is_upright_affine(self.state.transform) || !font.size.is_finite() || font.size <= 0.0 {
            return None;
        }
        let px = font.size * self.transform_scale() * self.scale_factor;
        if !(0.25..=MAX_TURNED_PX).contains(&px) {
            return None;
        }
        Some(round(px * 4.0) / 4.0 / font.size)
    }

    /// `text` as its mask rendered at `f` device pixels per logical pixel, drawn as an image quad
    /// that the transform carries, with picture glyphs on top. Coverage is one channel: subpixel
    /// stripes don't survive a turn.
    #[allow(clippy::too_many_arguments)]
    fn draw_text_turned(
        &mut self,
        text: &str,
        point: Point,
        font: &Font,
        paint: &Paint,
        rtl: Option<bool>,
        spacing: f32,
        f: f32,
    ) -> AureaResult<()> {
        if paint.color.a == 0 {
            return Ok(());
        }
        let size = FontRef::with_size(font, font.size * f);
        let spacing = spacing * f;
        let c = paint.color;
        let (ink, ascent, pad) =
            TEXT_RENDERER.render_text_ink(text, size, rtl, spacing, [c.r, c.g, c.b])?;
        let opacity = self.state.opacity;
        self.state.opacity = opacity * f32::from(c.a) / 255.0;
        if ink.width > 0 && ink.height > 0 {
            // the mask's corner and edges in logical units
            let h = ink.height as f32 / f;
            let (x, y) = (point.x - pad / f, point.y - (ascent + pad) / f);
            let w = ink.width as f32 / f;
            self.add_command(DrawCommand::DrawImageQuad(
                ink.clone(),
                Rect::new(0.0, 0.0, w * f, h * f),
                self.image_quad(Rect::new(x, y, w, h)),
                Sampling::Linear,
            ));
        }
        for glyph in TEXT_RENDERER
            .color_glyphs_tracked(text, size, rtl, spacing)?
            .iter()
        {
            let r = glyph.rect;
            let rect = Rect::new(
                point.x + r.x / f,
                point.y + r.y / f,
                r.width / f,
                r.height / f,
            );
            let image = &glyph.image;
            self.add_command(DrawCommand::DrawImageQuad(
                image.clone(),
                Rect::new(0.0, 0.0, image.width as f32, image.height as f32),
                self.image_quad(rect),
                Sampling::Linear,
            ));
        }
        self.state.opacity = opacity;
        Ok(())
    }

    /// `text` as filled glyph outlines, for a transform with a perspective part, or glyphs too
    /// big or small for a mask.
    fn draw_text_outlines(
        &mut self,
        text: &str,
        point: Point,
        font: &Font,
        paint: &Paint,
        rtl: Option<bool>,
        spacing: f32,
    ) -> AureaResult<()> {
        let shaped =
            TEXT_RENDERER.shape_tracked(text, FontRef::with_size(font, font.size), rtl, spacing)?;
        let mut path = Path::new();
        for (pen, glyph) in shaped.pen_positions() {
            if TEXT_RENDERER.draws_picture(glyph.face, glyph.id)? {
                continue;
            }
            let Some(outline) = TEXT_RENDERER.glyph_outline(glyph.face, glyph.id, shaped.size)?
            else {
                continue;
            };
            // the glyph's origin, placed as the run's mask places it
            let (dx, dy) = if shaped.vertical {
                (shaped.size / 2.0 + glyph.offset_x, pen + glyph.offset_y)
            } else {
                (pen + glyph.offset_x, glyph.offset_y)
            };
            let at = |p: Point| Point::new(point.x + dx + p.x, point.y + dy + p.y);
            for command in outline.commands {
                path.commands.push(match command {
                    PathCommand::MoveTo(p) => PathCommand::MoveTo(at(p)),
                    PathCommand::LineTo(p) => PathCommand::LineTo(at(p)),
                    PathCommand::QuadTo(c, p) => PathCommand::QuadTo(at(c), at(p)),
                    PathCommand::CubicTo(c0, c1, p) => PathCommand::CubicTo(at(c0), at(c1), at(p)),
                    PathCommand::Close => PathCommand::Close,
                });
            }
        }
        self.draw_path(&path, &Paint::new().color(paint.color))?;
        // pictures are drawn as images, which take the transform
        let size = FontRef::with_size(font, font.size);
        for glyph in TEXT_RENDERER
            .color_glyphs_tracked(text, size, rtl, spacing)?
            .iter()
        {
            let r = glyph.rect;
            let rect = Rect::new(point.x + r.x, point.y + r.y, r.width, r.height);
            self.draw_picture(&glyph.image, rect, paint)?;
        }
        Ok(())
    }

    /// The device-pixel axis of a linear gradient from `start` to `end` in local space, under a
    /// stretch or shear: its bands stay perpendicular to the local axis, which the transform tilts.
    /// `None` for a zero-length axis.
    fn device_axis(&self, start: Point, end: Point) -> Option<(Point, Point)> {
        let t = self.state.transform;
        let (dx, dy) = (end.x - start.x, end.y - start.y);
        let len2 = dx * dx + dy * dy;
        let det = t.m11 * t.m22 - t.m12 * t.m21;
        if !(len2 > 0.0 && len2.is_finite()) {
            return None;
        }
        // the gradient of the position along the axis, in device pixels
        let k = 1.0 / (det * len2 * self.scale_factor);
        let (gx, gy) = ((t.m22 * dx - t.m12 * dy) * k, (t.m11 * dy - t.m21 * dx) * k);
        let g2 = gx * gx + gy * gy;
        if !(g2 > 0.0 && g2.is_finite()) {
            return None;
        }
        let from = self.s_pt(start);
        Some((from, Point::new(from.x + gx / g2, from.y + gy / g2)))
    }

    /// A radial gradient under a stretch or shear, an ellipse in device pixels, sampled in local
    /// space.
    fn fill_stretched_radial(&mut self, gradient: &RadialGradient, rect: Rect) -> AureaResult<()> {
        if gradient.radius.is_nan() || gradient.radius <= 0.0 {
            return Ok(());
        }
        let lut = build_lut(gradient.stops());
        let (center, radius) = (gradient.center, gradient.radius);
        let mut what = FastHasher::default();
        "radial".hash(&mut what);
        for v in [center.x, center.y, radius] {
            v.to_bits().hash(&mut what);
        }
        lut.hash(&mut what);
        let what = what.finish_mixed();
        self.save()?;
        let filled = self.device_area(rect).map(|area| {
            self.draw_sampled(area, what, |p| {
                let d =
                    sqrt((p.x - center.x) * (p.x - center.x) + (p.y - center.y) * (p.y - center.y));
                let step = f32_to_usize_clamped(round((d / radius).clamp(0.0, 1.0) * 255.0));
                let argb = lut[step.min(255)];
                {
                    let [b, g, r, a] = argb.to_le_bytes();
                    Color::rgba(r, g, b, a)
                }
            });
        });
        self.restore()?;
        filled
    }

    /// A colour glyph's picture, faded as the text's paint is.
    fn draw_picture(&mut self, image: &Image, rect: Rect, paint: &Paint) -> AureaResult<()> {
        let fade = f32::from(paint.color.a) / 255.0;
        if fade == 0.0 {
            return Ok(());
        }
        let opacity = self.state.opacity;
        self.state.opacity = opacity * fade;
        let drawn = self.draw_image_rect(image, rect);
        self.state.opacity = opacity;
        drawn
    }

    /// Narrows the clip rect to `rect`, which is in physical pixels.
    fn narrow_clip(&mut self, rect: Rect) {
        self.state.clip_rect = Some(match self.state.clip_rect {
            Some(current) => intersect_rects(current, rect),
            None => rect,
        });
    }

    /// Records `command` as one display item under the current state and clip paths.
    fn add_command(&mut self, command: DrawCommand) {
        let mut cache_key = command_key(&command, &self.state, self.scale_factor);
        if self.clips.shared.is_some() {
            cache_key = under_clip(cache_key, self.clips.hash);
        }
        let bounds = command_bounds(&command);
        let opaque =
            is_opaque(&command) && self.state.opacity >= 1.0 && self.clips.shared.is_none();

        let index = DisplayIndex(self.next_index);
        self.next_index += 1;

        let blend = self.state.blend_mode;
        let item = match self.interactive {
            Some(id) => {
                DisplayItem::new_interactive(index, cache_key, bounds, opaque, id, blend, command)
            }
            None => DisplayItem::new(index, cache_key, bounds, opaque, blend, command),
        }
        .clip(self.state.clip_rect)
        .opacity(self.state.opacity)
        .clip_paths(self.clips.shared.clone());

        self.display_list.push(item);
    }

    /// A straight line drawn as a filled `rect`, snapped by [`snap_rule`] when snapping is on.
    fn draw_rule(&mut self, rect: Rect, color: Color) -> AureaResult<()> {
        if !self.snapping() {
            return self.draw_rect(rect, &fill_with(color));
        }
        let device = self.s_rect(rect);
        let rect = snap_rule(device, device.width >= device.height);
        self.add_command(DrawCommand::DrawRect(rect, fill_with(color)));
        Ok(())
    }
}

impl Sealed for RecordingContext<'_> {}

impl DrawingContext for RecordingContext<'_> {
    fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    fn set_size(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
    }

    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn clear(&mut self, color: Color) -> AureaResult<()> {
        self.add_command(DrawCommand::Clear(color));
        Ok(())
    }

    fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, paint: &Paint) -> AureaResult<()> {
        // Filling zero area drew a hairline whole and leaked bars along a clip edge. Stroke it.
        let stroke = paint.clone().style(PaintStyle::Stroke);
        let paint = &stroke;
        if let Some(rect) = rule_rect(x1, y1, x2, y2, paint) {
            return self.draw_rule(rect, paint.color);
        }

        let mut path = Path::new();
        path.commands.push(PathCommand::MoveTo(Point::new(x1, y1)));
        path.commands.push(PathCommand::LineTo(Point::new(x2, y2)));
        self.draw_path(&path, paint)
    }

    fn draw_round_rect(&mut self, rect: Rect, radius: f32, paint: &Paint) -> AureaResult<()> {
        if self.linear_map() == LinearMap::Singular {
            return Ok(());
        }
        if !self.upright_similar() || paint.dash.is_some() {
            return self.draw_path(&Path::rounded_rect(rect, radius), paint);
        }
        let (mut rect, mut paint) = (self.s_rect(rect), self.s_paint(paint));
        if self.snapping() {
            (rect, paint.stroke_width) = snap_rect(rect, &paint);
        }
        self.add_command(DrawCommand::DrawRoundRect(rect, self.s(radius), paint));
        Ok(())
    }

    fn draw_rect(&mut self, rect: Rect, paint: &Paint) -> AureaResult<()> {
        if paint.needs_path_stroke() && (paint.dash.is_some() || paint.line_join != LineJoin::Miter)
        {
            return self.draw_path(&quad_path(corners(rect)), paint);
        }
        if !self.transform_is_axis_aligned() {
            let path = quad_path(self.s_corners(rect));
            self.add_command(DrawCommand::DrawPath(path, self.s_paint(paint)));
            return Ok(());
        }
        let (mut rect, mut paint) = (self.s_rect(rect), self.s_paint(paint));
        if self.snapping() {
            (rect, paint.stroke_width) = snap_rect(rect, &paint);
        }
        self.add_command(DrawCommand::DrawRect(rect, paint));
        Ok(())
    }

    fn draw_shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        if self.linear_map() == LinearMap::Singular {
            return Ok(());
        }
        if !self.upright_similar() && !self.quarter_turn() {
            // blurred in local space, then turned or stretched: sampled there per device pixel
            let blur = blur.max(0.0);
            let reach = blur * 3.0 + 1.0;
            let local = Rect::new(
                rect.x - reach,
                rect.y - reach,
                rect.width + 2.0 * reach,
                rect.height + 2.0 * reach,
            );
            let bounds = path_bounds(&quad_path(self.s_corners(local)));
            let mut what = FastHasher::default();
            "shadow".hash(&mut what);
            for v in [rect.x, rect.y, rect.width, rect.height, radius, blur] {
                v.to_bits().hash(&mut what);
            }
            color.hash(&mut what);
            self.draw_sampled(bounds, what.finish_mixed(), |p| {
                let d = rounded_distance(rect, radius, p);
                let cover = if blur > 0.0 {
                    shadow_coverage(d, blur)
                } else {
                    (0.5 - d).clamp(0.0, 1.0)
                };
                let alpha = f32::from(color.a) * cover;
                Color::rgba(color.r, color.g, color.b, f32_to_u8_clamped(round(alpha)))
            });
            return Ok(());
        }
        self.add_command(DrawCommand::DrawShadow(
            self.s_rect(rect),
            self.s(radius),
            self.s(blur.max(0.0)),
            color,
        ));
        Ok(())
    }

    fn draw_shadow_path(
        &mut self,
        path: &Path,
        offset: Point,
        blur: f32,
        color: Color,
    ) -> AureaResult<()> {
        if color.a == 0 || self.linear_map() == LinearMap::Singular {
            return Ok(());
        }
        self.shadow_path(path, offset, blur, color)
    }

    fn backdrop(&mut self, shape: &Path, effects: &[Effect]) -> AureaResult<()> {
        if effects.is_empty() || shape.bounds().is_none() {
            return Ok(());
        }
        let mut scaled = Vec::with_capacity(effects.len());
        for effect in effects {
            scaled.push(match effect {
                Effect::Blur(radius) => Effect::Blur(self.s(*radius)),
                other => other.clone(),
            });
        }
        let effects: Arc<[Effect]> = scaled.into();
        let physical = self.physical_path(shape);
        let area = path_bounds(&physical);
        self.save()?;
        let recorded = self
            .clip_physical(physical)
            .map(|()| self.add_command(DrawCommand::Backdrop(area, effects)));
        self.restore()?;
        recorded
    }

    fn draw_circle(&mut self, center: Point, radius: f32, paint: &Paint) -> AureaResult<()> {
        if paint.style == PaintStyle::Stroke && paint.dash.is_some() {
            let mut path = Path::new();
            path.arc(center, radius, (0.0, TAU), false);
            path.commands.push(PathCommand::Close);
            return self.draw_path(&path, paint);
        }
        if self.linear_map() == LinearMap::Singular {
            return Ok(());
        }
        if !matches!(self.linear_map(), LinearMap::Similar(_)) {
            let mut path = Path::new();
            path.arc(center, radius, (0.0, TAU), false);
            path.commands.push(PathCommand::Close);
            return self.draw_path(&path, paint);
        }
        self.add_command(DrawCommand::DrawCircle(
            self.s_pt(center),
            self.s(radius),
            self.s_paint(paint),
        ));
        Ok(())
    }

    fn draw_columns(
        &mut self,
        x: f32,
        width: f32,
        spans: &[(f32, f32)],
        color: Color,
    ) -> AureaResult<()> {
        if spans.is_empty() {
            return Ok(());
        }
        if !self.transform_is_axis_aligned() {
            let paint = Paint::new().color(color);
            let mut left = x;
            for (top, bottom) in spans {
                self.draw_rect(Rect::new(left, *top, width, bottom - top), &paint)?;
                left += width;
            }
            return Ok(());
        }
        let first = self.s_pt(Point::new(x, 0.0)).x;
        let wide = self.s_pt(Point::new(x + width, 0.0)).x - first;
        let last = self.s_pt(Point::new(x + width * spans.len() as f32, 0.0)).x;
        let mut physical = Vec::with_capacity(spans.len());
        for &(top, bottom) in spans {
            let a = self.s_pt(Point::new(x, top)).y;
            let b = self.s_pt(Point::new(x, bottom)).y;
            physical.push((a.min(b), a.max(b)));
        }
        // Columns run left to right with a positive width; a mirror reverses their order.
        if wide < 0.0 {
            physical.reverse();
        }
        self.add_command(DrawCommand::DrawColumns(
            first.min(last),
            wide.abs(),
            physical,
            color,
        ));
        Ok(())
    }

    fn draw_path(&mut self, path: &Path, paint: &Paint) -> AureaResult<()> {
        if self.snapping()
            && paint.style == PaintStyle::Stroke
            && let [PathCommand::MoveTo(a), PathCommand::LineTo(b)] = path.commands[..]
            && let Some(rect) = rule_rect(a.x, a.y, b.x, b.y, paint)
        {
            return self.draw_rule(rect, paint.color);
        }
        let physical = self.physical_path(path);
        self.add_command(DrawCommand::DrawPath(physical, self.s_paint(paint)));
        Ok(())
    }

    fn draw_text(&mut self, text: &str, point: Point, paint: &Paint) -> AureaResult<()> {
        self.draw_text_with_font(text, point, &DEFAULT_FONT, paint)
    }

    fn draw_text_with_font(
        &mut self,
        text: &str,
        point: Point,
        font: &Font,
        paint: &Paint,
    ) -> AureaResult<()> {
        self.draw_text_directed(text, point, font, paint, None)
    }

    fn draw_text_directed(
        &mut self,
        text: &str,
        point: Point,
        font: &Font,
        paint: &Paint,
        rtl: Option<bool>,
    ) -> AureaResult<()> {
        self.draw_text_tracked(text, point, font, paint, rtl, 0.0)
    }

    fn draw_text_tracked(
        &mut self,
        text: &str,
        point: Point,
        font: &Font,
        paint: &Paint,
        rtl: Option<bool>,
        spacing: f32,
    ) -> AureaResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        if self.linear_map() == LinearMap::Singular {
            return Ok(());
        }
        if !self.upright_text() {
            if let Some(f) = self.turned_text_scale(font) {
                return self.draw_text_turned(text, point, font, paint, rtl, spacing, f);
            }
            return self.draw_text_outlines(text, point, font, paint, rtl, spacing);
        }

        // spacing is in logical px like the size, so it scales with the mask
        let physical_font = FontRef::with_size(font, self.s(font.size));
        let spacing = self.s(spacing);
        let (mask, ascent, pad) =
            TEXT_RENDERER.render_text_tracked(text, physical_font, rtl, spacing)?;
        if mask.width == 0 || mask.height == 0 {
            return Ok(());
        }

        let anchor = self.s_pt(point);
        let origin = Point::new(round(anchor.x - pad), round(anchor.y - ascent - pad));
        self.add_command(DrawCommand::DrawGlyphMask(mask, origin, paint.color));
        // emoji and other picture glyphs keep their own colors, over the mask
        let pen = Point::new(origin.x + pad, origin.y + round(ascent + pad));
        for glyph in TEXT_RENDERER
            .color_glyphs_tracked(text, physical_font, rtl, spacing)?
            .iter()
        {
            if paint.color.a == 0 {
                break;
            }
            let r = glyph.rect;
            let rect = Rect::new(pen.x + r.x, pen.y + r.y, r.width, r.height);
            let opacity = self.state.opacity;
            self.state.opacity = opacity * f32::from(paint.color.a) / 255.0;
            self.add_command(DrawCommand::DrawImageRect(
                glyph.image.clone(),
                rect,
                Sampling::Linear,
            ));
            self.state.opacity = opacity;
        }
        Ok(())
    }

    fn draw_image(&mut self, image: &Image, position: Point) -> AureaResult<()> {
        self.draw_image_rect(
            image,
            Rect::new(
                position.x,
                position.y,
                image.width as f32,
                image.height as f32,
            ),
        )
    }

    fn draw_image_rect(&mut self, image: &Image, dest: Rect) -> AureaResult<()> {
        self.ensure_image_transform()?;
        let command = if self.upright_image() {
            DrawCommand::DrawImageRect(image.clone(), self.s_rect(dest), self.state.sampling)
        } else {
            DrawCommand::DrawImageQuad(
                image.clone(),
                Rect::new(0.0, 0.0, image.width as f32, image.height as f32),
                self.image_quad(dest),
                self.state.sampling,
            )
        };
        self.add_command(command);
        Ok(())
    }

    fn draw_image_region(&mut self, image: &Image, src: Rect, dest: Rect) -> AureaResult<()> {
        self.ensure_image_transform()?;
        let command = if self.upright_image() {
            DrawCommand::DrawImageRegion(image.clone(), src, self.s_rect(dest), self.state.sampling)
        } else {
            DrawCommand::DrawImageQuad(
                image.clone(),
                src,
                self.image_quad(dest),
                self.state.sampling,
            )
        };
        self.add_command(command);
        Ok(())
    }

    fn set_sampling(&mut self, sampling: Sampling) -> AureaResult<()> {
        self.state.sampling = sampling;
        Ok(())
    }

    fn set_pixel_snap(&mut self, snap: bool) -> AureaResult<()> {
        self.state.pixel_snap = snap;
        Ok(())
    }

    fn draw_texture(&mut self, texture: GpuTexture, src: Rect, dest: Rect) -> AureaResult<()> {
        self.ensure_image_transform()?;
        let command = if self.upright_image() {
            DrawCommand::DrawTexture(texture, src, self.s_rect(dest), self.state.sampling)
        } else {
            DrawCommand::DrawTextureQuad(texture, src, self.image_quad(dest), self.state.sampling)
        };
        self.add_command(command);
        Ok(())
    }

    fn measure_text(&mut self, text: &str, font: &Font) -> AureaResult<TextMetrics> {
        if text.is_empty() {
            return Ok(NO_TEXT);
        }
        let sf = self.scale_factor;
        let physical_font = FontRef::with_size(font, font.size * sf);
        let m = TEXT_RENDERER.measure_text(text, physical_font)?;
        Ok(TextMetrics {
            width: m.width / sf,
            height: m.height / sf,
            ascent: m.ascent / sf,
            descent: m.descent / sf,
            advance: m.advance / sf,
        })
    }

    fn save(&mut self) -> AureaResult<()> {
        self.saves.push(Saved {
            state: self.state,
            clip_paths: self.clips.len(),
        });
        Ok(())
    }

    fn restore(&mut self) -> AureaResult<()> {
        if let Some(saved) = self.saves.pop() {
            self.state = saved.state;
            self.clips.truncate(self.display_list, saved.clip_paths);
        }
        Ok(())
    }

    fn transform(&mut self, transform: Transform) -> AureaResult<()> {
        self.state.transform = transform.multiply(self.state.transform);
        Ok(())
    }

    fn clip_rect(&mut self, rect: Rect) -> AureaResult<()> {
        if !self.transform_is_axis_aligned() {
            return self.clip_physical(quad_path(self.s_corners(rect)));
        }
        let mut r = self.s_rect(rect);
        if self.snapping() {
            r = snap_clip(r);
        }
        self.narrow_clip(r);
        Ok(())
    }

    fn clip_path(&mut self, path: &Path) -> AureaResult<()> {
        let physical = self.physical_path(path);
        self.clip_physical(physical)
    }

    fn set_alpha(&mut self, alpha: f32) -> AureaResult<()> {
        self.state.opacity = alpha;
        Ok(())
    }

    fn set_blend_mode(&mut self, mode: BlendMode) -> AureaResult<()> {
        self.state.blend_mode = mode;
        Ok(())
    }

    fn fill_linear_gradient(&mut self, gradient: &LinearGradient, rect: Rect) -> AureaResult<()> {
        self.fill_linear_gradient_stops(gradient.start, gradient.end, gradient.stops(), rect)
    }

    fn fill_linear_gradient_stops(
        &mut self,
        start: Point,
        end: Point,
        stops: &[GradientStop],
        rect: Rect,
    ) -> AureaResult<()> {
        let (start, end) = match self.linear_map() {
            LinearMap::Singular => return Ok(()),
            LinearMap::Similar(_) => (self.s_pt(start), self.s_pt(end)),
            LinearMap::General => match self.device_axis(start, end) {
                Some(axis) => axis,
                None => (self.s_pt(start), self.s_pt(end)),
            },
        };
        let g = LinearGradient::new(start, end);
        let g = match self.display_list.spilled_stops(stops) {
            Some(own) => g.with_stop_vec(own),
            None => g.with_stops(stops),
        };
        self.save()?;
        let filled = self
            .device_area(rect)
            .map(|area| self.add_command(DrawCommand::FillLinearGradient(g, area)));
        self.restore()?;
        filled
    }

    fn fill_radial_gradient(&mut self, gradient: &RadialGradient, rect: Rect) -> AureaResult<()> {
        match self.linear_map() {
            LinearMap::Singular => return Ok(()),
            LinearMap::General => return self.fill_stretched_radial(gradient, rect),
            LinearMap::Similar(_) => {}
        }
        let g = RadialGradient::new(self.s_pt(gradient.center), self.s(gradient.radius));
        let g = match self.display_list.spilled_stops(gradient.stops()) {
            Some(own) => g.with_stop_vec(own),
            None => g.with_stops(gradient.stops()),
        };
        self.save()?;
        let filled = self
            .device_area(rect)
            .map(|area| self.add_command(DrawCommand::FillRadialGradient(g, area)));
        self.restore()?;
        filled
    }

    fn hit_test_path(&mut self, path: &Path, point: Point) -> AureaResult<bool> {
        Ok(hit_test_path(path, point))
    }
}

#[cfg(test)]
mod tests {
    use aurea_math::{cos, sin};
    use core::f32::consts::{FRAC_PI_2, FRAC_PI_6};

    use crate::text::fonts;
    use std::thread::spawn;

    #[test]
    fn measuring_off_the_ui_thread_matches_drawing_widths() {
        let font = Font::new("", 16.0);
        let here = measure_text("Hello, measured world", &font).expect("measure");
        let there = spawn(move || measure_text("Hello, measured world", &Font::new("", 16.0)))
            .join()
            .expect("thread")
            .expect("measure");
        assert!(here.width > 0.0);
        assert_eq!(here.width, there.width);
        assert!(measure_text("ab", &font).expect("measure").width < here.width);
    }

    use super::*;
    use crate::CpuRasterizer;
    use crate::scene::display_list::CacheKey;

    mod counting {
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::cell::Cell;

        struct Counting;

        thread_local! {
            static MADE: Cell<u64> = const { Cell::new(0) };
        }

        #[global_allocator]
        static GLOBAL: Counting = Counting;

        /// Allocations this thread has made.
        pub(super) fn allocations() -> u64 {
            MADE.with(Cell::get)
        }

        fn count() {
            let _ = MADE.try_with(|made| made.set(made.get() + 1));
        }

        unsafe impl GlobalAlloc for Counting {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                count();
                unsafe { System.alloc(layout) }
            }

            unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
                count();
                unsafe { System.alloc_zeroed(layout) }
            }

            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                unsafe { System.dealloc(ptr, layout) }
            }

            unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
                count();
                unsafe { System.realloc(ptr, layout, size) }
            }
        }
    }

    /// Allocations the second frame of `draw` makes, after a first one filled the spare storage.
    fn second_frame_allocations(draw: impl Fn(&mut RecordingContext<'_>)) -> u64 {
        let mut list = DisplayList::new();
        let mut made = 0;
        for _ in 0..2 {
            list.clear();
            let before = counting::allocations();
            draw(&mut RecordingContext::new(&mut list, 200, 200));
            made = counting::allocations() - before;
        }
        made
    }

    #[test]
    fn drawing_the_same_paths_again_allocates_nothing() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(1.0, 1.0)));
        for i in 0..200 {
            path.commands
                .push(PathCommand::LineTo(Point::new(i as f32, 5.0)));
        }
        let paint = Paint::default().color(Color::rgb(9, 9, 9));
        let made = second_frame_allocations(|ctx| {
            for _ in 0..50 {
                ctx.draw_path(&path, &paint).expect("path");
            }
        });
        assert_eq!(made, 0);
    }

    #[test]
    fn filling_the_same_gradients_again_allocates_nothing() {
        let stops = [
            GradientStop::new(0.0, Color::rgb(255, 0, 0)),
            GradientStop::new(0.3, Color::rgb(255, 255, 0)),
            GradientStop::new(0.6, Color::rgb(0, 255, 0)),
            GradientStop::new(1.0, Color::rgb(0, 0, 255)),
        ];
        let made = second_frame_allocations(|ctx| {
            for _ in 0..50 {
                ctx.fill_linear_gradient_stops(
                    Point::new(0.0, 0.0),
                    Point::new(100.0, 0.0),
                    &stops,
                    Rect::new(0.0, 0.0, 100.0, 20.0),
                )
                .expect("gradient");
            }
        });
        assert_eq!(made, 0);
    }

    fn ctx_with(list: &mut DisplayList, scale: f32) -> RecordingContext<'_> {
        let mut ctx = RecordingContext::new(list, 100, 100);
        ctx.set_scale_factor(scale);
        ctx
    }

    #[test]
    fn emoji_pictures_turn_and_fade_with_their_text() {
        let _still = fonts::TEST_GUARD.read();
        let font = Font::new("", 24.0);
        let pictures = |turned: bool, alpha: u8| {
            let mut list = DisplayList::new();
            {
                let mut ctx = ctx_with(&mut list, 1.0);
                if turned {
                    ctx.rotate(0.5).expect("rotate");
                }
                let paint = Paint::default().color(Color::rgba(0, 0, 0, alpha));
                ctx.draw_text_with_font("a😀", Point::new(10.0, 40.0), &font, &paint)
                    .expect("text");
            }
            list.items()
                .iter()
                .filter(|i| {
                    matches!(
                        i.command,
                        DrawCommand::DrawImageRect(..) | DrawCommand::DrawImageQuad(..)
                    )
                })
                .map(|i| i.opacity)
                .collect::<Vec<_>>()
        };
        if pictures(false, 255).is_empty() {
            eprintln!("no color emoji font here; skipped");
            return;
        }
        assert_eq!(
            pictures(true, 255).len(),
            2,
            "turned text keeps its emoji beside its ink"
        );
        assert_eq!(pictures(false, 0), [], "invisible text, no picture");
        let half = pictures(false, 128)[0];
        assert!(
            (half - 128.0 / 255.0).abs() < 1e-6,
            "faded with the text: {half}"
        );
    }

    /// Wide enough for the text in any default font, with spacing.
    const SIDE: u32 = 260;

    /// Ink of `text` drawn at (30, 70), turned by `angle` about (80, 80): total alpha, centroid
    /// and bounds.
    fn turned_ink(angle: f32, spacing: f32) -> (f32, (f32, f32), [f32; 4]) {
        use crate::cpu::CpuRasterizer;
        use crate::{Renderer, Surface, SurfaceInfo};
        let _still = fonts::TEST_GUARD.read();
        let mut r = CpuRasterizer::with_size((SIDE, SIDE));
        let info = SurfaceInfo {
            width: SIDE,
            height: SIDE,
            scale_factor: 1.0,
            pixels: None,
        };
        r.init(Surface::Cpu, info).expect("init");
        {
            let mut ctx = r.begin_frame().expect("frame");
            ctx.translate(80.0, 80.0).expect("translate");
            ctx.rotate(angle).expect("rotate");
            ctx.translate(-80.0, -80.0).expect("translate");
            let paint = Paint::default().color(Color::rgb(0, 0, 0));
            ctx.draw_text_tracked(
                "Hamburg Wow",
                Point::new(30.0, 70.0),
                &Font::new("", 16.0),
                &paint,
                None,
                spacing,
            )
            .expect("text");
        }
        r.end_frame().expect("end");
        let (mut sum, mut cx, mut cy) = (0.0, 0.0, 0.0);
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (i, p) in r.pixels().iter().enumerate() {
            let a = (p >> 24) as f32 / 255.0;
            if a == 0.0 {
                continue;
            }
            let (x, y) = (
                (i % SIDE as usize) as f32 + 0.5,
                (i / SIDE as usize) as f32 + 0.5,
            );
            (sum, cx, cy) = (sum + a, cx + a * x, cy + a * y);
            bounds = [
                bounds[0].min(x - 0.5),
                bounds[1].min(y - 0.5),
                bounds[2].max(x + 0.5),
                bounds[3].max(y + 0.5),
            ];
        }
        (sum, (cx / sum, cy / sum), bounds)
    }

    #[test]
    fn a_hair_of_turn_draws_where_upright_text_does() {
        let (flat, flat_mid, flat_box) = turned_ink(0.0, 0.0);
        // a hair of turn takes the quad path with the same placement
        let (near, near_mid, near_box) = turned_ink(1e-3, 0.0);
        // same strongest-channel alpha as upright text
        assert!((near - flat).abs() < 0.08 * flat, "{near} against {flat}");
        for i in 0..4 {
            assert!(
                (near_box[i] - flat_box[i]).abs() <= 2.0,
                "{near_box:?} {flat_box:?}"
            );
        }
        assert!((near_mid.0 - flat_mid.0).abs() < 1.0 && (near_mid.1 - flat_mid.1).abs() < 1.0);
    }

    #[test]
    fn a_quarter_turn_lands_on_the_turned_bounds() {
        let (near, _, near_box) = turned_ink(1e-3, 0.0);
        // about (80, 80): (x, y) goes to (160 - y, x)
        let (quarter, _, quarter_box) = turned_ink(FRAC_PI_2, 0.0);
        assert!(
            (quarter - near).abs() < 0.03 * near,
            "{quarter} against {near}"
        );
        let want = [
            160.0 - near_box[3],
            near_box[0],
            160.0 - near_box[1],
            near_box[2],
        ];
        for i in 0..4 {
            assert!(
                (quarter_box[i] - want[i]).abs() <= 1.5,
                "{quarter_box:?} {want:?}"
            );
        }
    }

    #[test]
    fn thirty_degrees_turn_the_inks_centre_and_spacing_still_spreads_it() {
        let (near, near_mid, near_box) = turned_ink(1e-3, 0.0);
        let angle = FRAC_PI_6;
        let (turned, mid, _) = turned_ink(angle, 0.0);
        assert!(
            (turned - near).abs() < 0.05 * near,
            "{turned} against {near}"
        );
        let (dx, dy) = (near_mid.0 - 80.0, near_mid.1 - 80.0);
        let (c, s) = (cos(angle), sin(angle));
        let want = (80.0 + dx * c - dy * s, 80.0 + dx * s + dy * c);
        assert!(
            (mid.0 - want.0).abs() < 1.5 && (mid.1 - want.1).abs() < 1.5,
            "{mid:?} against {want:?}"
        );

        // letter spacing still spreads the turned run
        let (_, _, spaced) = turned_ink(1e-3, 2.0);
        assert!(spaced[2] - spaced[0] > near_box[2] - near_box[0] + 15.0);
    }

    /// The unnamed font and every installed one of the usual Latin faces.
    fn latin_fonts(size: f32) -> Vec<Font> {
        let installed = fonts::system_families();
        let mut out = vec![Font::new("", size)];
        for name in [
            "Segoe UI",
            "Arial",
            "Helvetica",
            "DejaVu Sans",
            "Liberation Sans",
        ] {
            if installed.iter().any(|family| family == name) {
                out.push(Font::new(name, size));
            }
        }
        out
    }

    #[test]
    fn plain_text_falls_back_like_a_layout() {
        let _still = fonts::TEST_GUARD.read();
        for font in latin_fonts(16.0) {
            let text = "A한글";
            let shaped = shape_text(text, &font).expect("shape");
            if shaped.glyphs.iter().any(|g| g.id == 0) {
                eprintln!("no font with hangul behind {:?}; skipped", font.family);
                continue;
            }
            let ink = |draw: &dyn Fn(&mut RecordingContext)| {
                let mut list = DisplayList::new();
                draw(&mut ctx_with(&mut list, 1.0));
                let DrawCommand::DrawGlyphMask(mask, ..) = &list.items()[0].command else {
                    panic!("glyph mask")
                };
                (mask.width, mask.coverage.iter().filter(|&&c| c > 0).count())
            };
            let layout = layout_text(text, &font, LayoutOptions::default()).expect("layout");
            let paint = Paint::default();
            let plain = ink(&|ctx| {
                ctx.draw_text_with_font(text, Point::new(0.0, 20.0), &font, &paint)
                    .expect("text");
            });
            let laid = ink(&|ctx| {
                ctx.draw_text_layout(&layout, Point::new(0.0, 0.0), &font, &paint)
                    .expect("text");
            });
            assert_eq!(plain, laid, "{:?}", font.family);
            let width = measure_text(text, &font).expect("measure").width;
            assert!(
                (width - layout.width).abs() < 0.5,
                "{:?}: {width} vs {}",
                font.family,
                layout.width
            );
        }
    }

    #[test]
    fn a_fallback_face_draws_at_its_own_weight_and_the_scaled_size() {
        let _still = fonts::TEST_GUARD.read();
        let text = "붙여넣기";
        let mask = |font: &Font, scale: f32| {
            let mut list = DisplayList::new();
            ctx_with(&mut list, scale)
                .draw_text_with_font(text, Point::new(0.0, 20.0), font, &Paint::default())
                .expect("text");
            let DrawCommand::DrawGlyphMask(mask, ..) = &list.items()[0].command else {
                panic!("glyph mask")
            };
            mask.height
        };
        for font in latin_fonts(13.0) {
            let shaped = shape_text(text, &font).expect("shape");
            if shaped.glyphs.iter().any(|g| g.id == 0) {
                eprintln!("no font with hangul behind {:?}; skipped", font.family);
                continue;
            }
            for glyph in &shaped.glyphs {
                let made = face_synthetic(glyph.face).expect("face");
                assert!(
                    made.is_none(),
                    "{:?} at regular weight: {made:?}",
                    font.family
                );
            }
            assert!(mask(&font, 1.5) > mask(&font, 1.0), "{:?}", font.family);
        }
    }

    #[test]
    fn a_layout_with_letter_spacing_draws_its_glyphs_spaced() {
        let font = Font::new("", 16.0);
        let mask_width = |spacing: f32| {
            let options = LayoutOptions::default().letter_spacing(spacing);
            let layout = layout_text("abcd", &font, options).expect("layout");
            let mut list = DisplayList::new();
            {
                let mut ctx = ctx_with(&mut list, 1.0);
                ctx.draw_text_layout(&layout, Point::new(0.0, 0.0), &font, &Paint::default())
                    .expect("text");
            }
            let DrawCommand::DrawGlyphMask(mask, ..) = &list.items()[0].command else {
                panic!("glyph mask")
            };
            mask.width as f32
        };
        let grown = mask_width(6.0) - mask_width(0.0);
        assert!((grown - 18.0).abs() <= 2.0, "grew by {grown}");
    }

    fn turned_shadow(list: &mut DisplayList, clip: Option<Rect>) {
        let mut ctx = ctx_with(list, 1.0);
        if let Some(clip) = clip {
            ctx.clip_rect(clip).expect("clip");
        }
        ctx.translate(14.0, 2.0).expect("translate");
        ctx.rotate(0.5).expect("rotate");
        ctx.draw_shadow(
            Rect::new(0.0, 0.0, 24.0, 16.0),
            4.0,
            3.0,
            Color::rgb(0, 0, 0),
        )
        .expect("shadow");
    }

    #[test]
    fn a_repeated_turned_shadow_keeps_its_key() {
        let keys = || {
            let mut list = DisplayList::new();
            turned_shadow(&mut list, None);
            list.items()
                .iter()
                .map(|item| item.cache_key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(), keys());
    }

    fn blob() -> Path {
        Path::rounded_rect(Rect::new(0.0, 0.0, 40.0, 30.0), 10.0)
    }

    fn path_shadow(scale: f32, blur: f32) -> Vec<u8> {
        CpuRasterizer::offscreen((96, 96), scale, |ctx| {
            ctx.draw_shadow_path(&blob(), Point::new(20.0, 16.0), blur, Color::rgb(0, 0, 0))
        })
        .expect("draw")
        .rgba
    }

    fn ink(rgba: &[u8]) -> f32 {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .map(|p| f32::from(p[3]))
            .sum()
    }

    #[test]
    fn a_path_shadow_without_blur_is_the_moved_fill() {
        let hard = CpuRasterizer::offscreen((96, 96), 1.0, |ctx| {
            let mut moved = Path::new();
            ctx.translate(20.0, 16.0)?;
            moved.commands.extend(blob().commands);
            ctx.draw_path(&moved, &Paint::new().color(Color::rgb(0, 0, 0)))
        })
        .expect("draw")
        .rgba;
        assert_eq!(path_shadow(1.0, 0.0), hard);
    }

    #[test]
    fn a_blurred_path_shadow_keeps_its_ink() {
        for scale in [1.0, 2.0] {
            let (hard, soft) = (ink(&path_shadow(scale, 0.0)), ink(&path_shadow(scale, 6.0)));
            assert!((soft - hard).abs() < hard * 0.03, "{scale}: {hard} {soft}");
        }
    }

    #[test]
    fn a_repeated_path_shadow_keeps_its_key() {
        let keys = || {
            let mut list = DisplayList::new();
            let mut ctx = ctx_with(&mut list, 2.0);
            ctx.draw_shadow_path(&blob(), Point::new(4.0, 4.0), 8.0, Color::rgb(0, 0, 0))
                .expect("shadow");
            list.items()
                .iter()
                .map(|item| item.cache_key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(), keys());
    }

    #[test]
    fn a_clip_between_pixels_only_cuts_a_turned_shadow() {
        let frame = |clip: Option<Rect>| {
            CpuRasterizer::offscreen((48, 48), 1.0, |ctx| {
                ctx.clear(Color::rgb(255, 255, 255))?;
                if let Some(clip) = clip {
                    ctx.clip_rect(clip)?;
                }
                ctx.translate(14.0, 2.0)?;
                ctx.rotate(0.5)?;
                ctx.draw_shadow(
                    Rect::new(0.0, 0.0, 24.0, 16.0),
                    4.0,
                    3.0,
                    Color::rgb(0, 0, 0),
                )
            })
            .expect("draw")
        };
        let free = frame(None);
        let clipped = frame(Some(Rect::new(5.5, 5.5, 29.4, 29.4)));
        for y in 6..34 {
            for x in 6..34 {
                let at = (y * 48 + x) * 4;
                assert_eq!(free.rgba[at], clipped.rgba[at], "({x}, {y})");
            }
        }
    }

    #[test]
    fn upright_text_is_stretched_and_mirrored_like_a_shape() {
        let _still = fonts::TEST_GUARD.read();
        let font = Font::new("", 24.0);
        let area = |sx: f32, sy: f32| {
            let mut list = DisplayList::new();
            {
                let mut ctx = ctx_with(&mut list, 1.0);
                ctx.scale(sx, sy).expect("scale");
                ctx.draw_text_with_font("Hamburg", Point::new(0.0, 0.0), &font, &Paint::default())
                    .expect("text");
            }
            // the box of the text's first command, as a shape under the same scale would give
            list.items()[0].bounds
        };
        let plain = area(1.0, 1.0);
        for (sx, sy) in [(3.0, 1.0), (1.0, 0.5), (-1.0, 1.0), (2.0, -2.0)] {
            let scaled = area(sx, sy);
            let (w, h) = (scaled.width / plain.width, scaled.height / plain.height);
            assert!(
                (w - sx.abs()).abs() < 0.2 * sx.abs(),
                "({sx}, {sy}) width x{w}"
            );
            assert!(
                (h - sy.abs()).abs() < 0.2 * sy.abs(),
                "({sx}, {sy}) height x{h}"
            );
            let (left, top) = (plain.x * sx, plain.y * sy);
            let (right, bottom) = ((plain.x + plain.width) * sx, (plain.y + plain.height) * sy);
            // the first edge of the mirrored box is where the plain box's edge is carried to
            assert!(
                (scaled.x - left.min(right)).abs() < 3.0 * sx.abs(),
                "({sx}, {sy}) x"
            );
            assert!(
                (scaled.y - top.min(bottom)).abs() < 3.0 * sy.abs(),
                "({sx}, {sy}) y"
            );
        }
    }

    #[test]
    fn a_layout_of_one_run_draws_in_the_runs_font_not_the_argument() {
        let (big, small) = (Font::new("", 32.0), Font::new("", 10.0));
        let layout =
            layout_runs("abc", &[(0..3, big.clone())], LayoutOptions::default()).expect("layout");
        let mask_height = |argument: &Font| {
            let mut list = DisplayList::new();
            ctx_with(&mut list, 1.0)
                .draw_text_layout(&layout, Point::new(0.0, 0.0), argument, &Paint::default())
                .expect("text");
            let DrawCommand::DrawGlyphMask(mask, ..) = &list.items()[0].command else {
                panic!("glyph mask")
            };
            mask.height
        };
        assert_eq!(mask_height(&small), mask_height(&big));
    }

    #[test]
    fn fractional_dpi_text_is_rasterized_at_device_size_and_pixel_aligned() {
        let font = Font::new("", 14.0);
        let mut heights = Vec::new();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut list = DisplayList::new();
            {
                let mut ctx = ctx_with(&mut list, scale);
                ctx.draw_text_with_font("Hello", Point::new(4.25, 30.75), &font, &Paint::default())
                    .expect("text");
            }
            let DrawCommand::DrawGlyphMask(mask, origin, _) = &list.items()[0].command else {
                panic!("glyph mask")
            };
            assert_eq!(origin.x, round(origin.x));
            assert_eq!(origin.y, round(origin.y));
            heights.push(mask.height);
        }
        assert!(
            heights[3] > heights[0],
            "HiDPI text must have more raster pixels"
        );
    }

    fn snapped_rects(rects: &[Rect]) -> Vec<Rect> {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            ctx.set_pixel_snap(true).expect("snap");
            for &rect in rects {
                ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
            }
        }
        list.items()
            .iter()
            .map(|item| match &item.command {
                DrawCommand::DrawRect(rect, _) => *rect,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    #[test]
    fn touching_snapped_rects_share_an_edge() {
        let out = snapped_rects(&[Rect::new(0.4, 0.0, 3.4, 1.0), Rect::new(3.8, 0.0, 2.0, 1.0)]);
        let (a, b) = (out[0], out[1]);
        assert_eq!(a.x + a.width, b.x, "no gap, no overlap: {a:?} {b:?}");
    }

    #[test]
    fn snapped_fill_edges_round_independently() {
        let out = snapped_rects(&[Rect::new(4.3, 0.0, 6.4, 1.0)]);
        assert_eq!(out[0].x, 4.0);
        assert_eq!(out[0].x + out[0].width, 11.0);
    }

    /// The first recorded command after `draw` ran on a snapping context at `scale`.
    fn snapped_command(
        scale: f32,
        draw: impl FnOnce(&mut RecordingContext<'_>),
    ) -> (DrawCommand, Option<Rect>) {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, scale);
            ctx.set_pixel_snap(true).expect("snap");
            draw(&mut ctx);
            ctx.draw_rect(Rect::new(0.0, 0.0, 1.0, 1.0), &Paint::default())
                .expect("probe");
        }
        let items = list.items();
        let last = items.last().expect("probe");
        (items[0].command.clone(), last.clip)
    }

    #[test]
    fn snapped_round_rects_land_on_whole_pixels() {
        let (command, _) = snapped_command(1.0, |ctx| {
            ctx.draw_round_rect(Rect::new(4.3, 0.4, 6.4, 5.2), 2.0, &Paint::default())
                .expect("draw");
        });
        let DrawCommand::DrawRoundRect(rect, ..) = command else {
            panic!("round rect")
        };
        assert_eq!((rect.x, rect.y), (4.0, 0.0));
        assert_eq!((rect.x + rect.width, rect.y + rect.height), (11.0, 6.0));
    }

    #[test]
    fn snapped_clips_cut_whole_pixels() {
        let (_, clip) = snapped_command(1.0, |ctx| {
            ctx.clip_rect(Rect::new(2.4, 1.6, 5.0, 3.0)).expect("clip");
        });
        let clip = clip.expect("clip");
        assert_eq!(
            (clip.x, clip.y, clip.width, clip.height),
            (2.0, 2.0, 5.0, 3.0)
        );
    }

    #[test]
    fn a_two_point_path_snaps_like_a_line() {
        let line = |ctx: &mut RecordingContext<'_>, as_path: bool| {
            let paint = Paint::new().style(PaintStyle::Stroke).stroke_width(1.0);
            if as_path {
                let mut path = Path::new();
                path.commands
                    .push(PathCommand::MoveTo(Point::new(1.2, 3.4)));
                path.commands
                    .push(PathCommand::LineTo(Point::new(9.7, 3.4)));
                ctx.draw_path(&path, &paint).expect("path");
            } else {
                ctx.draw_line(1.2, 3.4, 9.7, 3.4, &paint).expect("line");
            }
        };
        let (path, _) = snapped_command(1.0, |ctx| line(ctx, true));
        let (direct, _) = snapped_command(1.0, |ctx| line(ctx, false));
        let (DrawCommand::DrawRect(a, _), DrawCommand::DrawRect(b, _)) = (path, direct) else {
            panic!("rects")
        };
        assert_eq!(a, b);
    }

    #[test]
    fn snapping_waits_for_a_plain_or_whole_pixel_transform() {
        let rect_x = |transform: Transform| {
            let (command, _) = snapped_command(1.0, |ctx| {
                ctx.transform(transform).expect("transform");
                ctx.draw_rect(Rect::new(0.3, 0.0, 4.0, 1.0), &Paint::default())
                    .expect("rect");
            });
            let DrawCommand::DrawRect(rect, _) = command else {
                panic!("rect")
            };
            rect.x
        };
        assert_eq!(rect_x(Transform::translate(3.0, 0.0)), 3.0);
        assert!((rect_x(Transform::translate(3.5, 0.0)) - 3.8).abs() < 1e-5);
        assert!((rect_x(Transform::scale(2.0, 2.0)) - 0.6).abs() < 1e-5);
    }

    #[test]
    fn transforms_landing_in_the_same_place_share_a_key() {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            ctx.draw_rect(Rect::new(10.0, 10.0, 5.0, 5.0), &Paint::default())
                .expect("draw_rect");
            ctx.translate(10.0, 10.0).expect("translate");
            ctx.draw_rect(Rect::new(0.0, 0.0, 5.0, 5.0), &Paint::default())
                .expect("draw_rect");
        }

        let items = list.items();
        assert_eq!(
            items[0].cache_key, items[1].cache_key,
            "same pixels, so the damage diff should see no change"
        );
        assert_eq!(items[0].bounds, items[1].bounds);
    }

    #[test]
    fn a_transform_that_moves_a_shape_changes_its_key() {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            ctx.draw_rect(Rect::new(0.0, 0.0, 5.0, 5.0), &Paint::default())
                .expect("draw_rect");
            ctx.translate(7.0, 0.0).expect("translate");
            ctx.draw_rect(Rect::new(0.0, 0.0, 5.0, 5.0), &Paint::default())
                .expect("draw_rect");
        }

        let items = list.items();
        assert_ne!(items[0].cache_key, items[1].cache_key);
    }

    #[test]
    fn blend_mode_change_changes_cache_key() {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
            ctx.set_blend_mode(BlendMode::Multiply)
                .expect("set_blend_mode");
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
        }
        let items = list.items();
        assert_ne!(items[0].cache_key, items[1].cache_key);
    }

    #[test]
    fn clip_change_changes_cache_key() {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
            ctx.clip_rect(Rect::new(0.0, 0.0, 5.0, 5.0))
                .expect("clip_rect");
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
        }
        let items = list.items();
        assert_ne!(items[0].cache_key, items[1].cache_key);
    }

    /// Keys of the items drawn by `record`, which runs against a fresh context at scale 1.
    fn keys_of(record: impl FnOnce(&mut RecordingContext<'_>) -> AureaResult<()>) -> Vec<CacheKey> {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            record(&mut ctx).expect("record");
        }
        list.items().iter().map(|item| item.cache_key).collect()
    }

    #[test]
    fn a_path_with_another_fill_rule_has_another_key() {
        let nonzero = polygon_clip(12, 50.0, 50.0, 40.0);
        let even_odd = Path {
            fill_rule: FillRule::EvenOdd,
            ..nonzero.clone()
        };
        let keys = keys_of(|ctx| {
            ctx.draw_path(&nonzero, &Paint::default())?;
            ctx.draw_path(&even_odd, &Paint::default())
        });
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn stroke_joins_and_miters_change_round_rect_keys() {
        let rect = Rect::new(10.0, 10.0, 20.0, 20.0);
        let miter = Paint::new().style(PaintStyle::Stroke);
        let round = miter.clone().line_join(LineJoin::Round);
        let limited = miter.clone().miter_limit(2.0);
        let keys = keys_of(|ctx| {
            ctx.draw_round_rect(rect, 4.0, &miter)?;
            ctx.draw_round_rect(rect, 4.0, &round)?;
            ctx.draw_round_rect(rect, 4.0, &limited)
        });
        assert_ne!(keys[0], keys[1], "joins");
        assert_ne!(keys[0], keys[2], "miter limits");
    }

    #[test]
    fn items_under_one_clip_share_keys_across_recordings() {
        let clip = polygon_clip(12, 50.0, 50.0, 40.0);
        let first = clipped_keys(&clip, 2);
        assert_eq!(first[0], first[1], "same pixels under the same clip");
        assert_eq!(first, clipped_keys(&clip, 2));
    }

    fn clipped_keys(clip: &Path, rects: usize) -> Vec<CacheKey> {
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            ctx.set_path_clips(true);
            ctx.clip_path(clip).expect("clip_path");
            for _ in 0..rects {
                ctx.draw_rect(Rect::new(10.0, 10.0, 5.0, 5.0), &Paint::default())
                    .expect("draw_rect");
            }
        }
        list.items().iter().map(|item| item.cache_key).collect()
    }

    #[test]
    fn different_clip_paths_change_cache_keys() {
        let a = polygon_clip(12, 50.0, 50.0, 40.0);
        let b = polygon_clip(12, 51.0, 50.0, 40.0);
        assert_ne!(clipped_keys(&a, 1)[0], clipped_keys(&b, 1)[0]);
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            ctx.draw_rect(Rect::new(10.0, 10.0, 5.0, 5.0), &Paint::default())
                .expect("draw_rect");
        }
        assert_ne!(clipped_keys(&a, 1)[0], list.items()[0].cache_key);
    }

    #[test]
    fn restoring_past_a_clip_path_restores_unclipped_keys() {
        let clip = polygon_clip(12, 50.0, 50.0, 40.0);
        let rect = Rect::new(10.0, 10.0, 5.0, 5.0);
        let mut list = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut list, 1.0);
            ctx.set_path_clips(true);
            ctx.save().expect("save");
            ctx.clip_path(&clip).expect("clip_path");
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
            ctx.restore().expect("restore");
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
        }
        let mut plain = DisplayList::new();
        {
            let mut ctx = ctx_with(&mut plain, 1.0);
            ctx.draw_rect(rect, &Paint::default()).expect("draw_rect");
        }
        let items = list.items();
        assert_ne!(items[0].cache_key, plain.items()[0].cache_key);
        assert_eq!(items[1].cache_key, plain.items()[0].cache_key);
    }

    fn polygon_clip(points: usize, cx: f32, cy: f32, radius: f32) -> Path {
        use core::f32::consts::TAU;

        let mut path = Path::new();
        for i in 0..points {
            let angle = i as f32 / points as f32 * TAU;
            let p = Point::new(cx + radius * cos(angle), cy + radius * sin(angle));
            path.commands.push(if i == 0 {
                PathCommand::MoveTo(p)
            } else {
                PathCommand::LineTo(p)
            });
        }
        path.commands.push(PathCommand::Close);
        path
    }
}
