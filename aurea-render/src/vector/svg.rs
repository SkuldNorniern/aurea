//! A small SVG reader for icons and simple vector art.

use alloc::vec;
use alloc::vec::Vec;
use aurea_foundation::AureaResult;
use aurea_math::{round, sqrt};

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
use aurea_raster::paint::color::Color;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ink {
    None,
    Color(Color),
    /// Whatever the image is drawn in.
    Current,
}

#[derive(Debug, Clone)]
struct Shape {
    path: Path,
    fill: Ink,
    stroke: Ink,
    stroke_width: f32,
    line: Line,
    fill_opacity: f32,
    stroke_opacity: f32,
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
/// `fill`, `stroke`, the stroke and dash properties, `opacity` and `transform`. Gradients, text,
/// images and clip paths are not supported. `currentColor` takes the colour given to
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
    /// so is a translucent group whose shapes overlap: drawing that exactly needs a separate layer.
    pub fn parse(svg: &str) -> Result<Self, SvgError> {
        Self::read(svg, false)
    }

    /// Like [`parse`](Self::parse), but a translucent group's opacity is
    /// folded into its shapes even where they overlap, so overlaps come out
    /// darker than in an isolated group. For web content, where drawing an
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
        let mut tags = Tags { s: svg, i: 0 };
        while let Some(tag) = tags.next()? {
            let Tag {
                name,
                attrs,
                closing,
                empty,
                at,
            } = tag;
            if closing {
                if matches!(name, "g" | "svg") && stack.len() > 1 {
                    stack.pop();
                    image.close_group(groups.pop().flatten(), approximate)?;
                }
                continue;
            }
            let parent = *stack.last().unwrap_or(&Style::default());
            let style = apply_style(parent, attrs, at)?;
            let translucent = matches!(name, "svg" | "g") && style.opacity != parent.opacity;
            match name {
                "svg" => {
                    image.view_box = view_box(attrs, at)?;
                }
                "g" => {}
                _ => image.add_shape(name, attrs, style, at)?,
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
        name: &str,
        attrs: &str,
        style: Style,
        at: usize,
    ) -> Result<(), SvgError> {
        let Some(path) = shape_path(name, attrs, at)? else {
            return Ok(());
        };
        if style.opacity != 1.0
            && style.fill != Ink::None
            && style.stroke != Ink::None
            && style.stroke_width > 0.0
        {
            return Err(SvgError {
                at,
                reason: "isolated SVG object opacity is unsupported",
            });
        }
        self.push(path, style);
        Ok(())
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
                fill: Ink::Current,
                stroke: Ink::None,
                stroke_width: 0.0,
                line: Line::default(),
                fill_opacity: 1.0,
                stroke_opacity: 1.0,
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
            shape.fill = Ink::None;
            shape.stroke = Ink::Current;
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
            if let Some(c) = resolve(shape.fill, color, shape.fill_opacity) {
                ctx.draw_path(&shape.path, &Paint::new().color(c))?;
            }
            if let Some(c) = resolve(shape.stroke, color, shape.stroke_opacity) {
                let line = shape.line;
                let mut paint = Paint::new()
                    .color(c)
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

    fn push(&mut self, mut path: Path, style: Style) {
        path.fill_rule = style.fill_rule;
        let t = style.transform;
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
            fill: style.fill,
            stroke: style.stroke,
            stroke_width: style.stroke_width * sqrt(det),
            line,
            fill_opacity: style.fill_opacity * style.opacity,
            stroke_opacity: style.stroke_opacity * style.opacity,
        });
    }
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
            let pad = if shape.stroke == Ink::None {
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

fn resolve(ink: Ink, current: Color, opacity: f32) -> Option<Color> {
    let c = match ink {
        Ink::None => return None,
        Ink::Color(c) => c,
        Ink::Current => current,
    };
    let a = round(f32::from(c.a) * opacity.clamp(0.0, 1.0));
    (a > 0.0).then(|| Color::rgba(c.r, c.g, c.b, f32_to_u8_clamped(a)))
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

fn apply_style(parent: Style, attrs: &str, at: usize) -> Result<Style, SvgError> {
    let mut s = parent;
    let bad = |reason| SvgError { at, reason };
    if let Some(v) = property(attrs, "fill") {
        s.fill = ink(v).ok_or(bad("bad fill"))?;
    }
    if let Some(v) = property(attrs, "stroke") {
        s.stroke = ink(v).ok_or(bad("bad stroke"))?;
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

fn ink(v: &str) -> Option<Ink> {
    let v = v.trim();
    if v == "none" || v == "transparent" {
        return Some(Ink::None);
    }
    if v == "currentColor" {
        return Some(Ink::Current);
    }
    if let Some(hex) = v.strip_prefix('#') {
        let digit = |i: usize, n: usize| u8::from_str_radix(hex.get(i..i + n)?, 16).ok();
        return match hex.len() {
            3 => Some(Ink::Color(Color::rgb(
                digit(0, 1)? * 17,
                digit(1, 1)? * 17,
                digit(2, 1)? * 17,
            ))),
            6 => Some(Ink::Color(Color::rgb(
                digit(0, 2)?,
                digit(2, 2)?,
                digit(4, 2)?,
            ))),
            _ => None,
        };
    }
    if let Some(args) = v.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let n: Vec<f32> = numbers(args).collect();
        let byte = |f: f32| f32_to_u8_clamped(round(f));
        if let [r, g, b] = n[..] {
            return Some(Ink::Color(Color::rgb(byte(r), byte(g), byte(b))));
        }
        return None;
    }
    let named = match v {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "gray" | "grey" => (128, 128, 128),
        "orange" => (255, 165, 0),
        _ => return None,
    };
    Some(Ink::Color(Color::rgb(named.0, named.1, named.2)))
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

    #[test]
    fn reads_the_view_box_and_every_shape() {
        let img = VectorImage::parse(ICON).unwrap();
        assert_eq!(img.view_box, Rect::new(0.0, 0.0, 24.0, 24.0));
        assert_eq!(img.shapes.len(), 3);
        let rect = &img.shapes[2];
        assert_eq!(
            (rect.fill, rect.stroke),
            (Ink::Color(Color::rgb(0, 0, 0)), Ink::None)
        );
    }

    fn starts_at(shape: &Shape) -> Option<Point> {
        match shape.path.commands.first() {
            Some(PathCommand::MoveTo(p)) => Some(*p),
            _ => None,
        }
    }

    #[test]
    fn translucent_groups_fold_into_apart_shapes_and_reject_overlap() {
        let overlapping = "<svg viewBox='0 0 4 4'><g opacity='0.5'><rect width='4' height='4' fill='red'/><rect width='4' height='4' fill='red'/></g></svg>";
        let err = VectorImage::parse(overlapping).unwrap_err();
        assert_eq!(err.reason, "isolated SVG group opacity is unsupported");
        let unclosed = overlapping.trim_end_matches("</g></svg>");
        assert!(
            VectorImage::parse(unclosed).is_err(),
            "the same group left open"
        );
        let nested = "<svg viewBox='0 0 8 4' opacity='0.5'><g><rect width='4' height='4'/></g><rect x='2' width='4' height='4'/></svg>";
        assert!(VectorImage::parse(nested).is_err());
        let folded = VectorImage::parse_approximate(overlapping).unwrap();
        assert!(folded.shapes.iter().all(|s| s.fill_opacity == 0.5));
        // Apart, each shape composites once either way: the opacity folds in.
        let apart = VectorImage::parse("<svg viewBox='0 0 10 4'><g opacity='0.5'><rect width='3' height='4' fill='red'/><rect x='6' width='3' height='4' fill='red'/></g></svg>").unwrap();
        assert!(apart.shapes.iter().all(|s| s.fill_opacity == 0.5));
        assert!(VectorImage::parse("<svg opacity='0.5' viewBox='0 0 4 4'/>").is_ok());
        assert!(
            VectorImage::parse("<svg viewBox='0 0 4 4'><g style='opacity:0.5'/></svg>").is_ok()
        );
        assert!(VectorImage::parse("<svg viewBox='0 0 4 4'><g opacity='1'><rect opacity='0.5' width='4' height='4'/></g></svg>").is_ok());
    }

    #[test]
    fn supported_shape_opacity_has_the_expected_pixel_alpha() {
        use crate::{CpuRasterizer, Renderer};
        let image = VectorImage::parse(
            "<svg viewBox='0 0 4 4'><rect opacity='0.5' width='4' height='4' fill='red'/></svg>",
        )
        .unwrap();
        let mut raster = CpuRasterizer::with_size((4, 4));
        {
            let mut ctx = raster.begin_frame().unwrap();
            ctx.clear(Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            })
            .unwrap();
            image
                .draw(
                    ctx.as_mut(),
                    Rect::new(0.0, 0.0, 4.0, 4.0),
                    Color::rgb(0, 0, 0),
                )
                .unwrap();
        }
        raster.end_frame().unwrap();
        let frame = raster.frame_output().unwrap();
        assert!((127..=128).contains(&(frame.words()[10] >> 24)));
        assert!(VectorImage::parse("<svg viewBox='0 0 4 4'><rect opacity='0.5' width='4' height='4' fill='red' stroke='red'/></svg>").is_err());
    }

    #[test]
    fn groups_pass_styles_and_transforms_down() {
        let img = VectorImage::parse(ICON).unwrap();
        let circle = &img.shapes[0];
        assert_eq!((circle.fill, circle.stroke), (Ink::None, Ink::Current));
        assert_eq!(circle.stroke_width, 2.0);
        assert_eq!(starts_at(circle), Some(Point::new(20.0, 12.0)));
    }

    #[test]
    fn style_attributes_override_presentation_ones() {
        let line = &VectorImage::parse(ICON).unwrap().shapes[1];
        assert_eq!(line.stroke, Ink::Color(Color::rgb(255, 0, 0)));
        assert_eq!(line.stroke_opacity, 0.5);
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
    fn colours() {
        assert_eq!(ink("#fff"), Some(Ink::Color(Color::rgb(255, 255, 255))));
        assert_eq!(ink("#102030"), Some(Ink::Color(Color::rgb(16, 32, 48))));
        assert_eq!(ink("rgb(1, 2, 3)"), Some(Ink::Color(Color::rgb(1, 2, 3))));
        assert_eq!(ink("bogus"), None);
    }

    #[test]
    fn line_caps_joins_and_dashes_are_read_and_passed_down() {
        let img = VectorImage::parse(
            "<svg viewBox='0 0 24 24' stroke='red' stroke-linecap='round' stroke-linejoin='round'>\
             <g transform='scale(2)' stroke-dasharray='1 2' stroke-dashoffset='1'>\
             <path d='M0 0h4'/></g>\
             <path d='M0 0h4' style='stroke-linecap: square; stroke-linejoin: bevel; stroke-miterlimit: 2'/>\
             <path d='M0 0h4' stroke-linejoin='miter-clip' stroke-dasharray='none'/></svg>",
        )
        .unwrap();
        let [dashed, square, clip] = &img.shapes[..] else {
            panic!("three shapes");
        };
        assert_eq!(
            (dashed.line.cap, dashed.line.join),
            (LineCap::Round, LineJoin::Round)
        );
        let dash = dashed.line.dash.expect("dashed");
        assert_eq!(dash.lengths(), [2.0, 4.0], "scaled with the shape");
        assert_eq!(dash.offset, 2.0);
        assert_eq!(
            (square.line.cap, square.line.join, square.line.miter_limit),
            (LineCap::Square, LineJoin::Bevel, 2.0)
        );
        assert_eq!(clip.line.join, LineJoin::Miter);
        assert_eq!(clip.line.dash, None);
        assert!(VectorImage::parse("<svg><path d='M0 0h1' stroke-linecap='blob'/></svg>").is_err());
        assert!(
            VectorImage::parse("<svg><path d='M0 0h1' stroke-dasharray='1 -2'/></svg>").is_err()
        );
    }

    #[test]
    fn a_round_capped_dot_draws_and_a_butt_one_does_not() {
        use crate::{CpuRasterizer, Renderer};
        let alpha_at_centre = |cap: &str| {
            let image = VectorImage::parse(&format!(
                "<svg viewBox='0 0 8 8'><path d='M4 4h0' stroke='red' stroke-width='4' stroke-linecap='{cap}'/></svg>"
            ))
            .unwrap();
            let mut raster = CpuRasterizer::with_size((8, 8));
            {
                let mut ctx = raster.begin_frame().unwrap();
                ctx.clear(Color::rgba(0, 0, 0, 0)).unwrap();
                image
                    .draw(
                        ctx.as_mut(),
                        Rect::new(0.0, 0.0, 8.0, 8.0),
                        Color::rgb(0, 0, 0),
                    )
                    .unwrap();
            }
            raster.end_frame().unwrap();
            raster.frame_output().unwrap().words()[4 * 8 + 4] >> 24
        };
        assert_ne!(alpha_at_centre("round"), 0);
        assert_eq!(alpha_at_centre("butt"), 0);
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        assert!(VectorImage::parse("<svg viewBox='0 0 1'>").is_err());
        assert!(VectorImage::parse("<svg><path d='M0 0 L'/></svg>").is_err());
        assert!(VectorImage::parse("<svg><rect width=\"x\"").is_err());
    }
}
