//! A small SVG reader for icons and simple vector art.

mod gradient;

use alloc::vec;
use alloc::vec::Vec;
use aurea_foundation::AureaResult;
use mantissa::{round, sqrt};

use self::gradient::{Gradients, Ground, Placed, tight_bounds};
use super::color;
use super::path_data::{SvgError, append_path_data};
use crate::drawing::DrawingContext;
use crate::types::Transform;
use aurea_raster::geometry::path::FillRule;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u8_clamped;
use aurea_raster::paint::Dash;
use aurea_raster::paint::LineCap;
use aurea_raster::paint::LineJoin;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::paint::brush::Brush;
use aurea_raster::paint::color::Color;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ink {
    None,
    Color(Color),
    /// Whatever the image is drawn in.
    Current,
    /// One of the file's gradients, and what stands in where it paints nothing.
    Gradient(usize, Otherwise),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Otherwise {
    None,
    Color(Color),
    Current,
}

/// What a fill or stroke is painted with, opacity counted in.
#[derive(Debug, Clone)]
enum Coat {
    Brush(Brush),
    /// Whatever the image is drawn in, at this opacity.
    Current(f32),
    /// A gradient with stops in that colour, at this opacity.
    Follows(Placed, f32),
}

#[derive(Debug, Clone)]
struct Shape {
    path: Path,
    fill: Option<Coat>,
    stroke: Option<Coat>,
    stroke_width: f32,
    line: Line,
}

/// How a stroke ends, turns and dashes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    cap: LineCap,
    join: LineJoin,
    miter_limit: f32,
    dash: Option<Dash>,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 4.0,
            dash: None,
        }
    }
}

/// An SVG read into shapes, drawn scaled to fit any rect.
///
/// Reads `svg`, `g`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline` and `polygon`, with
/// `fill`, `stroke`, the stroke and dash properties, `opacity` and `transform`, painted in colours
/// or with a `linearGradient` or `radialGradient`. Patterns, text, images, `use` and clip paths are
/// not supported. `currentColor` takes the colour given to
/// [`draw`](Self::draw).
///
/// ```
/// use aurea_render::vector::VectorImage;
/// use aurea_render::{Color, CpuRasterizer, Rect};
///
/// let svg = r#"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/></svg>"#;
/// let image = VectorImage::parse(svg).expect("valid svg");
/// let pixels = CpuRasterizer::offscreen((48, 48), 1.0, |ctx| {
///     image.draw(ctx, Rect::new(0.0, 0.0, 48.0, 48.0), Color::rgb(0, 0, 0))
/// })
/// .expect("draw");
/// assert_eq!((pixels.width, pixels.height), (48, 48));
/// ```
#[derive(Debug, Clone)]
pub struct VectorImage {
    /// The viewBox: what the image's coordinates span.
    pub view_box: Rect,
    shapes: Vec<Shape>,
}

#[derive(Clone, Copy)]
struct Style {
    fill: Ink,
    stroke: Ink,
    stroke_width: f32,
    line: Line,
    fill_rule: FillRule,
    opacity: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
    transform: Transform,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: Ink::Color(Color::rgb(0, 0, 0)),
            stroke: Ink::None,
            stroke_width: 1.0,
            line: Line::default(),
            fill_rule: FillRule::NonZero,
            opacity: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            transform: Transform::identity(),
        }
    }
}

impl VectorImage {
    /// Reads SVG text. Unknown elements are skipped. Malformed markup or values are an error, and
    /// so is a translucent group whose shapes overlap, or a translucent shape with both a fill and
    /// a stroke: drawing those exactly needs a separate layer. A `url(#..)` that names no gradient
    /// is one as well, unless a colour to fall back on follows it.
    pub fn parse(svg: &str) -> Result<Self, SvgError> {
        Self::read(svg, false)
    }

    /// Like [`parse`](Self::parse), but opacity is folded into each fill and
    /// stroke even where they overlap, so overlaps come out
    /// darker than in an isolated group, and a `url(..)` it can't read paints nothing. For web content, where drawing an
    /// approximation beats drawing nothing.
    pub fn parse_approximate(svg: &str) -> Result<Self, SvgError> {
        Self::read(svg, true)
    }

    fn read(svg: &str, approximate: bool) -> Result<Self, SvgError> {
        let mut image = Self {
            view_box: Rect::new(0.0, 0.0, 0.0, 0.0),
            shapes: Vec::new(),
        };
        let mut stack: Vec<Style> = vec![Style::default()];
        // For each open group: where its shapes start, if it is translucent.
        let mut groups: Vec<Option<(usize, usize)>> = vec![None];
        let gradients = Gradients::read(svg)?;
        let mut tags = Tags { s: svg, i: 0 };
        while let Some(tag) = &tags.next_drawn()? {
            let Tag {
                name,
                attrs,
                closing,
                empty,
                at,
            } = *tag;
            if closing {
                if matches!(name, "g" | "svg") && stack.len() > 1 {
                    stack.pop();
                    image.close_group(groups.pop().flatten(), approximate)?;
                }
                continue;
            }
            let parent = *stack.last().unwrap_or(&Style::default());
            let style = apply_style(parent, attrs, at, &gradients, approximate)?;
            let translucent = matches!(name, "svg" | "g") && style.opacity != parent.opacity;
            match name {
                "svg" => {
                    image.view_box = view_box(attrs, at)?;
                }
                "g" => {}
                _ => image.add_shape(tag, style, &gradients, approximate)?,
            }
            if matches!(name, "g" | "svg") && !empty {
                stack.push(style);
                groups.push(translucent.then_some((image.shapes.len(), at)));
            }
        }
        // a group left open ends with the text, under the same rule as a closed one
        while groups.len() > 1 {
            image.close_group(groups.pop().flatten(), approximate)?;
        }
        Ok(image)
    }

    /// Ends a group; a translucent one (`start` of its shapes, where it began) must not overlap
    /// itself unless `approximate`, since folding its opacity into each shape is exact only then.
    fn close_group(
        &self,
        group: Option<(usize, usize)>,
        approximate: bool,
    ) -> Result<(), SvgError> {
        match group {
            Some((start, at)) if !approximate && overlapping(&self.shapes[start..]) => {
                Err(SvgError {
                    at,
                    reason: "isolated SVG group opacity is unsupported",
                })
            }
            _ => Ok(()),
        }
    }

    fn add_shape(
        &mut self,
        tag: &Tag<'_>,
        style: Style,
        gradients: &Gradients<'_>,
        approximate: bool,
    ) -> Result<(), SvgError> {
        let at = tag.at;
        let Some(path) = shape_path(tag.name, tag.attrs, at)? else {
            return Ok(());
        };
        if !approximate
            && style.opacity != 1.0
            && style.fill != Ink::None
            && style.stroke != Ink::None
            && style.stroke_width > 0.0
        {
            return Err(SvgError {
                at,
                reason: "isolated SVG object opacity is unsupported",
            });
        }
        self.push(path, style, gradients)
    }

    /// An image that draws nothing.
    pub fn empty(view_box: Rect) -> Self {
        Self {
            view_box,
            shapes: Vec::new(),
        }
    }

    /// Whether the image draws nothing.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// A single path from SVG path data, filled in the drawing colour, in a `view_box` that its
    /// coordinates span.
    ///
    /// ```
    /// use aurea_render::vector::VectorImage;
    /// use aurea_render::{Color, CpuRasterizer, Rect};
    ///
    /// let view = Rect::new(0.0, 0.0, 24.0, 24.0);
    /// let square = VectorImage::from_path_data("M 0 0 H 24 V 24 H 0 Z", view).expect("path data");
    /// let pixels = CpuRasterizer::offscreen((24, 24), 1.0, |ctx| {
    ///     square.draw(ctx, Rect::new(0.0, 0.0, 24.0, 24.0), Color::rgb(0, 0, 0))
    /// })
    /// .expect("draw");
    /// assert_eq!(&pixels.rgba[..4], &[0, 0, 0, 255]);
    /// ```
    pub fn from_path_data(d: &str, view_box: Rect) -> Result<Self, SvgError> {
        let mut path = Path::new();
        append_path_data(d, &mut path)?;
        Ok(Self {
            view_box,
            shapes: vec![Shape {
                path,
                fill: Some(Coat::Current(1.0)),
                stroke: None,
                stroke_width: 0.0,
                line: Line::default(),
            }],
        })
    }

    /// Like [`from_path_data`](Self::from_path_data), stroked rather than filled: how line icons
    /// are drawn.
    ///
    /// ```
    /// use aurea_render::vector::VectorImage;
    /// use aurea_render::{Color, CpuRasterizer, Rect};
    ///
    /// let line = VectorImage::stroked_path_data("M 0 12 H 24", Rect::new(0.0, 0.0, 24.0, 24.0), 2.0)
    ///     .expect("path data");
    /// let pixels = CpuRasterizer::offscreen((24, 24), 1.0, |ctx| {
    ///     line.draw(ctx, Rect::new(0.0, 0.0, 24.0, 24.0), Color::rgb(0, 0, 0))
    /// })
    /// .expect("draw");
    /// assert_eq!(pixels.rgba[(12 * 24 + 12) * 4 + 3], 255);
    /// assert_eq!(pixels.rgba[(2 * 24 + 12) * 4 + 3], 0);
    /// ```
    pub fn stroked_path_data(d: &str, view_box: Rect, width: f32) -> Result<Self, SvgError> {
        let mut image = Self::from_path_data(d, view_box)?;
        if let Some(shape) = image.shapes.first_mut() {
            shape.fill = None;
            shape.stroke = Some(Coat::Current(1.0));
            shape.stroke_width = width;
        }
        Ok(image)
    }

    /// Draws the image into `dest`, scaled to fit and centred, with `currentColor` as `color`.
    pub fn draw(&self, ctx: &mut dyn DrawingContext, dest: Rect, color: Color) -> AureaResult<()> {
        let vb = self.view_box;
        if vb.width <= 0.0 || vb.height <= 0.0 || dest.width <= 0.0 || dest.height <= 0.0 {
            return Ok(());
        }
        let scale = (dest.width / vb.width).min(dest.height / vb.height);
        let x = dest.x + (dest.width - vb.width * scale) / 2.0 - vb.x * scale;
        let y = dest.y + (dest.height - vb.height * scale) / 2.0 - vb.y * scale;
        // the canvas places the shapes, so none is copied
        ctx.save()?;
        let drawn = ctx
            .translate(x, y)
            .and_then(|()| ctx.scale(scale, scale))
            .and_then(|()| self.draw_shapes(ctx, color));
        ctx.restore()?;
        drawn
    }

    fn draw_shapes(&self, ctx: &mut dyn DrawingContext, color: Color) -> AureaResult<()> {
        for shape in &self.shapes {
            if let Some(brush) = shape.fill.as_ref().map(|coat| coat.brush(color)) {
                ctx.draw_path(&shape.path, &Paint::new().brush(brush))?;
            }
            if let Some(brush) = shape.stroke.as_ref().map(|coat| coat.brush(color)) {
                let line = shape.line;
                let mut paint = Paint::new()
                    .brush(brush)
                    .style(PaintStyle::Stroke)
                    .stroke_width(shape.stroke_width)
                    .line_cap(line.cap)
                    .line_join(line.join)
                    .miter_limit(line.miter_limit);
                paint.dash = line.dash;
                ctx.draw_path(&shape.path, &paint)?;
            }
        }
        Ok(())
    }

    fn push(
        &mut self,
        mut path: Path,
        style: Style,
        gradients: &Gradients<'_>,
    ) -> Result<(), SvgError> {
        path.fill_rule = style.fill_rule;
        let t = style.transform;
        let gradient = |ink| matches!(ink, Ink::Gradient(..));
        let ground = Ground {
            bounds: (gradient(style.fill) || gradient(style.stroke))
                .then(|| tight_bounds(&path))
                .flatten(),
            view_box: self.view_box,
            transform: t,
        };
        let fill_opacity = style.fill_opacity * style.opacity;
        let stroke_opacity = style.stroke_opacity * style.opacity;
        let fill = coat(style.fill, fill_opacity, gradients, ground)?;
        let stroke = coat(style.stroke, stroke_opacity, gradients, ground)?;
        if t != Transform::identity() {
            for c in &mut path.commands {
                *c = map_command(*c, &|p| t.map_point(p));
            }
        }
        let det = (t.m11 * t.m22 - t.m12 * t.m21).abs();
        let mut line = style.line;
        line.dash = line.dash.map(|dash| dash.scaled(sqrt(det)));
        self.shapes.push(Shape {
            path,
            fill,
            stroke,
            stroke_width: style.stroke_width * sqrt(det),
            line,
        });
        Ok(())
    }
}

impl Coat {
    fn brush(&self, current: Color) -> Brush {
        match self {
            Self::Brush(brush) => brush.clone(),
            Self::Current(opacity) => fade(current, *opacity).into(),
            Self::Follows(gradient, opacity) => gradient.brush(current, *opacity),
        }
    }
}

/// What `ink` paints on `ground`. None when nothing shows.
fn coat(
    ink: Ink,
    opacity: f32,
    gradients: &Gradients<'_>,
    ground: Ground,
) -> Result<Option<Coat>, SvgError> {
    let ink = match ink {
        Ink::Gradient(index, otherwise) => match gradients.place(index, ground)? {
            Some(placed) if placed.follows_current() => {
                return Ok(Some(Coat::Follows(placed, opacity)));
            }
            Some(placed) => {
                let brush = placed.brush(Color::rgba(0, 0, 0, 0), opacity);
                return Ok(Some(Coat::Brush(brush)));
            }
            None => otherwise.ink(),
        },
        ink => ink,
    };
    Ok(match ink {
        Ink::Color(color) => Some(fade(color, opacity))
            .filter(|color| color.a > 0)
            .map(|color| Coat::Brush(color.into())),
        Ink::Current if opacity > 0.0 => Some(Coat::Current(opacity)),
        Ink::None | Ink::Current | Ink::Gradient(..) => None,
    })
}

/// Elements that only hold what others refer to.
fn holds_unseen(name: &str) -> bool {
    matches!(
        name,
        "defs" | "symbol" | "clipPath" | "mask" | "marker" | "pattern"
    )
}

/// Whether any two shapes' painted bounds overlap.
fn overlapping(shapes: &[Shape]) -> bool {
    // Past this many shapes, assume they do rather than compare every pair.
    const MAX_SHAPES: usize = 256;
    if shapes.len() > MAX_SHAPES {
        return true;
    }
    let bounds: Vec<Option<Rect>> = shapes
        .iter()
        .map(|shape| {
            let b = shape.path.bounds()?;
            // Strokes reach half their width outside the path, and
            // anti-aliasing a pixel further.
            let pad = if shape.stroke.is_none() {
                0.0
            } else {
                shape.stroke_width / 2.0
            } + 0.5;
            Some(Rect::new(
                b.x - pad,
                b.y - pad,
                b.width + 2.0 * pad,
                b.height + 2.0 * pad,
            ))
        })
        .collect();
    bounds.iter().enumerate().any(|(i, a)| {
        bounds[i + 1..]
            .iter()
            .any(|b| matches!((a, b), (Some(a), Some(b)) if a.intersects(*b)))
    })
}

fn map_command(c: PathCommand, f: &impl Fn(Point) -> Point) -> PathCommand {
    match c {
        PathCommand::MoveTo(p) => PathCommand::MoveTo(f(p)),
        PathCommand::LineTo(p) => PathCommand::LineTo(f(p)),
        PathCommand::QuadTo(a, p) => PathCommand::QuadTo(f(a), f(p)),
        PathCommand::CubicTo(a, b, p) => PathCommand::CubicTo(f(a), f(b), f(p)),
        PathCommand::Close => PathCommand::Close,
    }
}

fn fade(c: Color, opacity: f32) -> Color {
    c.with_alpha(f32_to_u8_clamped(round(
        f32::from(c.a) * opacity.clamp(0.0, 1.0),
    )))
}

struct Tag<'a> {
    name: &'a str,
    attrs: &'a str,
    closing: bool,
    empty: bool,
    at: usize,
}

struct Tags<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Tags<'a> {
    /// The next tag outside elements that only hold what others refer to.
    fn next_drawn(&mut self) -> Result<Option<Tag<'a>>, SvgError> {
        let mut depth = 0_usize;
        while let Some(tag) = self.next()? {
            if holds_unseen(tag.name) {
                if tag.closing {
                    depth = depth.saturating_sub(1);
                } else if !tag.empty {
                    depth += 1;
                }
            } else if depth == 0 {
                return Ok(Some(tag));
            }
        }
        Ok(None)
    }

    fn next(&mut self) -> Result<Option<Tag<'a>>, SvgError> {
        loop {
            let Some(open) = self.s[self.i..].find('<') else {
                return Ok(None);
            };
            let at = self.i + open;
            let rest = &self.s[at..];
            let skip = |end: &str| {
                rest.find(end).map(|e| at + e + end.len()).ok_or(SvgError {
                    at,
                    reason: "unterminated markup",
                })
            };
            if rest.starts_with("<!--") {
                self.i = skip("-->")?;
                continue;
            }
            if rest.starts_with("<?") || rest.starts_with("<!") {
                self.i = skip(">")?;
                continue;
            }
            let end = tag_end(rest).ok_or(SvgError {
                at,
                reason: "unterminated tag",
            })?;
            self.i = at + end + 1;
            let body = &rest[1..end];
            let closing = body.starts_with('/');
            let body = body.trim_start_matches('/');
            let empty = body.ends_with('/');
            let body = body.trim_end_matches('/');
            let name_end = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
            let name = &body[..name_end];
            let name = name.rsplit(':').next().unwrap_or(name);
            return Ok(Some(Tag {
                name,
                attrs: &body[name_end..],
                closing,
                empty,
                at,
            }));
        }
    }
}

fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attrs;
    loop {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next()?;
        if q != '"' && q != '\'' {
            return None;
        }
        let close = after[1..].find(q)?;
        let value = &after[1..1 + close];
        if key == name {
            return Some(value);
        }
        rest = &after[close + 2..];
    }
}

fn property<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let from_style = attr(attrs, "style").and_then(|style| {
        style.split(';').find_map(|decl| {
            let (k, v) = decl.split_once(':')?;
            (k.trim() == name).then(|| v.trim())
        })
    });
    from_style.or_else(|| attr(attrs, name))
}

fn number(attrs: &str, name: &str, at: usize) -> Result<f32, SvgError> {
    match attr(attrs, name) {
        None => Ok(0.0),
        Some(v) => length(v).ok_or(SvgError {
            at,
            reason: "bad number",
        }),
    }
}

fn length(v: &str) -> Option<f32> {
    v.trim().trim_end_matches("px").parse().ok()
}

fn numbers(s: &str) -> impl Iterator<Item = f32> + '_ {
    s.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse().ok())
}

fn view_box(attrs: &str, at: usize) -> Result<Rect, SvgError> {
    if let Some(v) = attr(attrs, "viewBox") {
        let n: Vec<f32> = numbers(v).collect();
        if let [x, y, w, h] = n[..] {
            return Ok(Rect::new(x, y, w, h));
        }
        return Err(SvgError {
            at,
            reason: "bad viewBox",
        });
    }
    let w = attr(attrs, "width").and_then(length).unwrap_or(0.0);
    let h = attr(attrs, "height").and_then(length).unwrap_or(0.0);
    Ok(Rect::new(0.0, 0.0, w, h))
}

fn apply_style(
    parent: Style,
    attrs: &str,
    at: usize,
    gradients: &Gradients<'_>,
    approximate: bool,
) -> Result<Style, SvgError> {
    let mut s = parent;
    let bad = |reason| SvgError { at, reason };
    let paint = |v: &str| {
        let unread = approximate && v.trim_start().starts_with("url(");
        paint(v, gradients).or(unread.then_some(Ink::None))
    };
    if let Some(v) = property(attrs, "fill") {
        s.fill = paint(v).ok_or(bad("bad fill"))?;
    }
    if let Some(v) = property(attrs, "stroke") {
        s.stroke = paint(v).ok_or(bad("bad stroke"))?;
    }
    if let Some(v) = property(attrs, "stroke-width") {
        s.stroke_width = length(v).ok_or(bad("bad stroke-width"))?;
    }
    apply_line(&mut s.line, attrs, at)?;
    if let Some(v) = property(attrs, "fill-rule") {
        s.fill_rule = if v == "evenodd" {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        };
    }
    let fraction = |v: &str| v.trim().parse::<f32>().ok().map(|f| f.clamp(0.0, 1.0));
    if let Some(v) = property(attrs, "opacity") {
        s.opacity *= fraction(v).ok_or(bad("bad opacity"))?;
    }
    if let Some(v) = property(attrs, "fill-opacity") {
        s.fill_opacity = fraction(v).ok_or(bad("bad fill-opacity"))?;
    }
    if let Some(v) = property(attrs, "stroke-opacity") {
        s.stroke_opacity = fraction(v).ok_or(bad("bad stroke-opacity"))?;
    }
    if let Some(v) = attr(attrs, "transform") {
        s.transform = transform(v)
            .ok_or(bad("bad transform"))?
            .multiply(parent.transform);
    }
    Ok(s)
}

fn apply_line(line: &mut Line, attrs: &str, at: usize) -> Result<(), SvgError> {
    let bad = |reason| SvgError { at, reason };
    if let Some(v) = property(attrs, "stroke-linecap") {
        line.cap = match v {
            "butt" => LineCap::Butt,
            "round" => LineCap::Round,
            "square" => LineCap::Square,
            _ => return Err(bad("bad stroke-linecap")),
        };
    }
    if let Some(v) = property(attrs, "stroke-linejoin") {
        line.join = match v {
            // SVG 2 joins fall back to a miter, as SVG 1.1 readers do
            "miter" | "miter-clip" | "arcs" => LineJoin::Miter,
            "round" => LineJoin::Round,
            "bevel" => LineJoin::Bevel,
            _ => return Err(bad("bad stroke-linejoin")),
        };
    }
    if let Some(v) = property(attrs, "stroke-miterlimit") {
        line.miter_limit = length(v)
            .filter(|limit| *limit >= 1.0)
            .ok_or(bad("bad stroke-miterlimit"))?;
    }
    if let Some(v) = property(attrs, "stroke-dasharray") {
        let offset = line.dash.map_or(0.0, |dash| dash.offset);
        line.dash = if v == "none" {
            None
        } else {
            let lengths: Vec<f32> = v
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|t| !t.is_empty())
                .map(|t| length(t).filter(|l| *l >= 0.0))
                .collect::<Option<_>>()
                .filter(|l: &Vec<f32>| !l.is_empty())
                .ok_or(bad("bad stroke-dasharray"))?;
            // all zero draws solid, as SVG says
            Dash::new(&lengths, offset)
        };
    }
    if let Some(v) = property(attrs, "stroke-dashoffset") {
        let offset = length(v).ok_or(bad("bad stroke-dashoffset"))?;
        if let Some(dash) = line.dash.as_mut() {
            dash.offset = offset;
        }
    }
    Ok(())
}

impl Otherwise {
    const fn ink(self) -> Ink {
        match self {
            Self::None => Ink::None,
            Self::Color(color) => Ink::Color(color),
            Self::Current => Ink::Current,
        }
    }
}

/// A colour, or `url(#id)` with maybe a colour after it to fall back on.
fn paint(v: &str, gradients: &Gradients<'_>) -> Option<Ink> {
    let Some((target, after)) = v
        .trim()
        .strip_prefix("url(")
        .and_then(|v| v.split_once(')'))
    else {
        return ink(v);
    };
    let after = after.trim();
    let otherwise = if after.is_empty() {
        None
    } else {
        Some(ink(after)?)
    };
    let id = target
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
        .strip_prefix('#')?;
    match gradients.find(id) {
        Some(index) => Some(Ink::Gradient(
            index,
            match otherwise {
                Some(Ink::Color(color)) => Otherwise::Color(color),
                Some(Ink::Current) => Otherwise::Current,
                _ => Otherwise::None,
            },
        )),
        None => otherwise,
    }
}

fn ink(v: &str) -> Option<Ink> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("transparent") {
        return Some(Ink::None);
    }
    if v.eq_ignore_ascii_case("currentColor") {
        return Some(Ink::Current);
    }
    color::parse(v).map(Ink::Color)
}

fn transform(v: &str) -> Option<Transform> {
    let mut total = Transform::identity();
    let mut rest = v.trim();
    while !rest.is_empty() {
        let open = rest.find('(')?;
        let close = open + rest[open..].find(')')?;
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let n: Vec<f32> = numbers(&rest[open + 1..close]).collect();
        let t = match (name, &n[..]) {
            ("translate", [x]) => Transform::translate(*x, 0.0),
            ("translate", [x, y]) => Transform::translate(*x, *y),
            ("scale", [s]) => Transform::scale(*s, *s),
            ("scale", [x, y]) => Transform::scale(*x, *y),
            ("rotate", [a]) => Transform::rotate(a.to_radians()),
            ("rotate", [a, cx, cy]) => Transform::translate(-cx, -cy)
                .multiply(Transform::rotate(a.to_radians()))
                .multiply(Transform::translate(*cx, *cy)),
            ("matrix", [a, b, c, d, e, f]) => Transform {
                m11: *a,
                m12: *b,
                m21: *c,
                m22: *d,
                m31: *e,
                m32: *f,
                ..Transform::identity()
            },
            _ => return None,
        };
        total = t.multiply(total);
        rest = rest[close + 1..].trim();
    }
    Some(total)
}

fn shape_path(name: &str, attrs: &str, at: usize) -> Result<Option<Path>, SvgError> {
    let n = |k: &str| number(attrs, k, at);
    let mut path = Path::new();
    match name {
        "path" => {
            let Some(d) = attr(attrs, "d") else {
                return Ok(None);
            };
            append_path_data(d, &mut path).map_err(|e| SvgError {
                at: at + e.at,
                reason: e.reason,
            })?;
        }
        "rect" => {
            let (w, h) = (n("width")?, n("height")?);
            if w <= 0.0 || h <= 0.0 {
                return Ok(None);
            }
            let r = Rect::new(n("x")?, n("y")?, w, h);
            let rx = attr(attrs, "rx")
                .or(attr(attrs, "ry"))
                .and_then(length)
                .unwrap_or(0.0);
            if rx > 0.0 {
                path.push_rounded_rect(r, rx);
            } else {
                polygon(
                    &mut path,
                    &[
                        Point::new(r.x, r.y),
                        Point::new(r.x + w, r.y),
                        Point::new(r.x + w, r.y + h),
                        Point::new(r.x, r.y + h),
                    ],
                    true,
                );
            }
        }
        "circle" => {
            let r = n("r")?;
            ellipse(&mut path, Point::new(n("cx")?, n("cy")?), r, r);
        }
        "ellipse" => ellipse(
            &mut path,
            Point::new(n("cx")?, n("cy")?),
            n("rx")?,
            n("ry")?,
        ),
        "line" => polygon(
            &mut path,
            &[
                Point::new(n("x1")?, n("y1")?),
                Point::new(n("x2")?, n("y2")?),
            ],
            false,
        ),
        "polyline" | "polygon" => {
            let pts: Vec<f32> = attr(attrs, "points")
                .map(|p| numbers(p).collect())
                .unwrap_or_default();
            let points: Vec<Point> = pts
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[x, y]| Point::new(x, y))
                .collect();
            polygon(&mut path, &points, name == "polygon");
        }
        _ => return Ok(None),
    }
    Ok((!path.commands.is_empty()).then_some(path))
}

fn polygon(path: &mut Path, points: &[Point], closed: bool) {
    let Some((&first, rest)) = points.split_first() else {
        return;
    };
    path.commands.push(PathCommand::MoveTo(first));
    path.commands
        .extend(rest.iter().map(|&p| PathCommand::LineTo(p)));
    if closed {
        path.commands.push(PathCommand::Close);
    }
}

fn ellipse(path: &mut Path, c: Point, rx: f32, ry: f32) {
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let k = 0.552_284_8;
    let (kx, ky) = (rx * k, ry * k);
    let p = Point::new;
    path.commands.extend_from_slice(&[
        PathCommand::MoveTo(p(c.x + rx, c.y)),
        PathCommand::CubicTo(
            p(c.x + rx, c.y + ky),
            p(c.x + kx, c.y + ry),
            p(c.x, c.y + ry),
        ),
        PathCommand::CubicTo(
            p(c.x - kx, c.y + ry),
            p(c.x - rx, c.y + ky),
            p(c.x - rx, c.y),
        ),
        PathCommand::CubicTo(
            p(c.x - rx, c.y - ky),
            p(c.x - kx, c.y - ry),
            p(c.x, c.y - ry),
        ),
        PathCommand::CubicTo(
            p(c.x + kx, c.y - ry),
            p(c.x + rx, c.y - ky),
            p(c.x + rx, c.y),
        ),
        PathCommand::Close,
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICON: &str = r##"<?xml version="1.0"?>
        <!-- a test icon -->
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
          <g transform="translate(2 2)">
            <circle cx="10" cy="10" r="8"/>
            <path d="M6 10h8" style="stroke: #f00; stroke-opacity: 0.5"/>
          </g>
          <rect x="0" y="0" width="4" height="4" fill="black" stroke="none"/>
        </svg>"##;

    fn starts_at(shape: &Shape) -> Option<Point> {
        match shape.path.commands.first() {
            Some(PathCommand::MoveTo(p)) => Some(*p),
            _ => None,
        }
    }

    fn color_of(coat: &Option<Coat>) -> Option<Color> {
        coat.as_ref()
            .map(|coat| coat.brush(Color::rgb(0, 0, 0)).color())
    }

    #[test]
    fn groups_pass_styles_and_transforms_down() {
        let img = VectorImage::parse(ICON).unwrap();
        let circle = &img.shapes[0];
        assert!(circle.fill.is_none() && matches!(circle.stroke, Some(Coat::Current(_))));
        assert_eq!(circle.stroke_width, 2.0);
        assert_eq!(starts_at(circle), Some(Point::new(20.0, 12.0)));
    }

    #[test]
    fn style_attributes_override_presentation_ones() {
        let line = &VectorImage::parse(ICON).unwrap().shapes[1];
        assert_eq!(color_of(&line.stroke), Some(Color::rgba(255, 0, 0, 128)));
        assert_eq!(starts_at(line), Some(Point::new(8.0, 12.0)));
    }

    #[test]
    fn transform_lists_apply_right_to_left() {
        let t = transform("translate(10,0) scale(2)").unwrap();
        assert_eq!(t.map_point(Point::new(1.0, 0.0)), Point::new(12.0, 0.0));
        assert!(transform(")(").is_none());
        assert!(transform("scale(2) )translate(1(").is_none());
    }

    #[test]
    fn a_translucent_shape_with_fill_and_stroke_reads_only_approximately() {
        let svg =
            "<svg viewBox='0 0 9 9'><rect width='4' height='4' stroke='red' opacity='.5'/></svg>";
        assert!(VectorImage::parse(svg).is_err());
        let shape = &VectorImage::parse_approximate(svg).unwrap().shapes[0];
        assert_eq!(color_of(&shape.fill), Some(Color::rgba(0, 0, 0, 128)));
        assert_eq!(color_of(&shape.stroke), Some(Color::rgba(255, 0, 0, 128)));
    }

    #[test]
    fn what_defs_hold_is_not_drawn() {
        let svg = "<svg viewBox='0 0 9 9'><defs><g><path d='M0 0H9V9'/></g></defs>\
                   <path d='M0 0H9'/></svg>";
        assert_eq!(VectorImage::parse(svg).unwrap().shapes.len(), 1);
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        assert!(VectorImage::parse("<svg viewBox='0 0 1'>").is_err());
        assert!(VectorImage::parse("<svg><path d='M0 0 L'/></svg>").is_err());
        assert!(VectorImage::parse("<svg><rect width=\"x\"").is_err());
    }
}
