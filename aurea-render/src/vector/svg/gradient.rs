//! `linearGradient` and `radialGradient`, and what each paints on one shape.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::iter::successors;
use mantissa::sqrt;

use super::{Ink, SvgError, Tags, attr, fade, ink, length, property, transform};
use crate::types::Transform;
use aurea_raster::geometry::path::{Path, PathCommand};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::brush::Brush;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::{GradientSpread, GradientStop, LinearGradient, RadialGradient};

/// How many gradients one may take its attributes from, itself counted. Ends a loop of them.
const MAX_CHAIN: usize = 16;

#[derive(Debug, Clone, Copy)]
struct Stop {
    offset: f32,
    ink: Ink,
    opacity: f32,
}

#[derive(Debug)]
struct Element<'a> {
    id: &'a str,
    attrs: &'a str,
    radial: bool,
    stops: Vec<Stop>,
    at: usize,
}

/// Every gradient of a file, read before its shapes: one may be used above where it is.
#[derive(Debug, Default)]
pub(super) struct Gradients<'a>(Vec<Element<'a>>);

#[derive(Debug, Clone, Copy)]
enum Line {
    Linear(Point, Point),
    /// The start circle, then the end one.
    Radial((Point, f32), (Point, f32)),
}

/// A gradient placed on one shape.
#[derive(Debug, Clone)]
pub(super) struct Placed {
    line: Line,
    spread: GradientSpread,
    transform: Transform,
    stops: Arc<[Stop]>,
}

/// What a gradient lies on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ground {
    /// The shape's own box, without its stroke.
    pub bounds: Option<Rect>,
    pub view_box: Rect,
    /// From the shape's space to the image's.
    pub transform: Transform,
}

impl<'a> Gradients<'a> {
    pub fn read(svg: &'a str) -> Result<Self, SvgError> {
        let mut all = Self::default();
        if !svg.contains("Gradient") {
            return Ok(all);
        }
        let mut tags = Tags { s: svg, i: 0 };
        let mut open = false;
        while let Some(tag) = tags.next()? {
            match tag.name {
                "linearGradient" | "radialGradient" => {
                    open = !tag.closing && !tag.empty;
                    if !tag.closing {
                        all.0.push(Element {
                            id: attr(tag.attrs, "id").unwrap_or_default(),
                            attrs: tag.attrs,
                            radial: tag.name == "radialGradient",
                            stops: Vec::new(),
                            at: tag.at,
                        });
                    }
                }
                "stop" if open && !tag.closing => {
                    if let Some(gradient) = all.0.last_mut() {
                        gradient.stops.push(stop(tag.attrs, tag.at)?);
                    }
                }
                _ => {}
            }
        }
        Ok(all)
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.0.iter().position(|gradient| gradient.id == id)
    }

    /// Gradient `index`, then each one it refers to.
    fn chain(&self, index: usize) -> impl Iterator<Item = &Element<'a>> {
        let next = |gradient: &&Element<'a>| {
            let href = attr(gradient.attrs, "href").or(attr(gradient.attrs, "xlink:href"))?;
            self.0.get(self.find(href.trim().strip_prefix('#')?)?)
        };
        successors(self.0.get(index), next).take(MAX_CHAIN)
    }

    /// Gradient `index` on `ground`. None when it paints nothing there: it has no stops, or
    /// follows the box of a shape that has no width or height.
    pub fn place(&self, index: usize, ground: Ground) -> Result<Option<Placed>, SvgError> {
        let Some(own) = self.0.get(index) else {
            return Ok(None);
        };
        let bad = |reason| SvgError { at: own.at, reason };
        let find = |name: &str| self.chain(index).find_map(|g| attr(g.attrs, name));
        let boxed = find("gradientUnits").is_none_or(|units| units.trim() != "userSpaceOnUse");
        let view = ground.view_box;
        let (space, across, down) = if boxed {
            let Some(b) = ground.bounds.filter(|b| b.width > 0.0 && b.height > 0.0) else {
                return Ok(None);
            };
            let to_box =
                Transform::scale(b.width, b.height).multiply(Transform::translate(b.x, b.y));
            (to_box, 1.0, 1.0)
        } else {
            (Transform::identity(), view.width, view.height)
        };
        let own_transform = match find("gradientTransform") {
            Some(v) => transform(v).ok_or(bad("bad gradientTransform"))?,
            None => Transform::identity(),
        };
        let diagonal = sqrt((across * across + down * down) / 2.0);
        let part = |name: &str, whole: f32, otherwise: f32| match find(name) {
            Some(v) => part_of(v, whole).ok_or(bad("bad gradient coordinate")),
            None => Ok(otherwise),
        };
        let line = if own.radial {
            let center = Point::new(
                part("cx", across, across / 2.0)?,
                part("cy", down, down / 2.0)?,
            );
            let focus = Point::new(part("fx", across, center.x)?, part("fy", down, center.y)?);
            Line::Radial(
                (focus, part("fr", diagonal, 0.0)?),
                (center, part("r", diagonal, diagonal / 2.0)?),
            )
        } else {
            Line::Linear(
                Point::new(part("x1", across, 0.0)?, part("y1", down, 0.0)?),
                Point::new(part("x2", across, across)?, part("y2", down, 0.0)?),
            )
        };
        let stops = self.chain(index).map(|g| &g.stops).find(|s| !s.is_empty());
        Ok(stops.map(|stops| Placed {
            line,
            spread: match find("spreadMethod").map(str::trim) {
                Some("reflect") => GradientSpread::Reflect,
                Some("repeat") => GradientSpread::Repeat,
                _ => GradientSpread::Pad,
            },
            transform: own_transform.multiply(space).multiply(ground.transform),
            stops: stops.as_slice().into(),
        }))
    }
}

impl Placed {
    /// Whether it changes with the colour the image is drawn in.
    pub fn follows_current(&self) -> bool {
        self.stops.iter().any(|stop| stop.ink == Ink::Current)
    }

    pub fn brush(&self, current: Color, opacity: f32) -> Brush {
        let stops: Vec<GradientStop> = self
            .stops
            .iter()
            .map(|stop| {
                let color = match stop.ink {
                    Ink::Color(color) => color,
                    Ink::Current => current,
                    Ink::None | Ink::Gradient(..) => Color::rgba(0, 0, 0, 0),
                };
                GradientStop::new(stop.offset, fade(color, stop.opacity * opacity))
            })
            .collect();
        let last = stops.last().map(|stop| stop.color);
        // a line or circle of no size is all past its end
        let sized = match self.line {
            Line::Linear(start, end) => start != end,
            Line::Radial(_, (_, radius)) => radius > 0.0,
        };
        match (self.line, last) {
            (_, Some(color)) if !sized || stops.len() == 1 => color.into(),
            (Line::Linear(start, end), _) => LinearGradient::new(start, end)
                .with_stops(&stops)
                .spread(self.spread)
                .transform(self.transform)
                .into(),
            (Line::Radial((focus, first), (center, radius)), _) => {
                let gradient = RadialGradient::new(center, radius);
                let gradient = if focus == center && first == 0.0 {
                    gradient
                } else {
                    gradient.start_circle(focus, first)
                };
                gradient
                    .with_stops(&stops)
                    .spread(self.spread)
                    .transform(self.transform)
                    .into()
            }
        }
    }
}

fn stop(attrs: &str, at: usize) -> Result<Stop, SvgError> {
    let bad = |reason| SvgError { at, reason };
    let fraction = |v: &str| part_of(v, 1.0).map(|f| f.clamp(0.0, 1.0));
    let offset = attr(attrs, "offset").map_or(Some(0.0), fraction);
    let opacity = property(attrs, "stop-opacity").map_or(Some(1.0), fraction);
    let color = property(attrs, "stop-color").map_or(Some(Ink::Color(Color::rgb(0, 0, 0))), ink);
    Ok(Stop {
        offset: offset.ok_or(bad("bad stop offset"))?,
        ink: color.ok_or(bad("bad stop-color"))?,
        opacity: opacity.ok_or(bad("bad stop-opacity"))?,
    })
}

/// A number, or a percentage of `whole`.
fn part_of(v: &str, whole: f32) -> Option<f32> {
    let value = match v.trim().strip_suffix('%') {
        Some(percent) => percent.parse::<f32>().ok()? / 100.0 * whole,
        None => length(v)?,
    };
    value.is_finite().then_some(value)
}

/// The box `path` itself fills. [`Path::bounds`] holds the control points too, which lie outside.
pub(super) fn tight_bounds(path: &Path) -> Option<Rect> {
    let mut span: Option<(Point, Point)> = None;
    let mut take = |p: Point| {
        let (low, high) = span.unwrap_or((p, p));
        span = Some((
            Point::new(low.x.min(p.x), low.y.min(p.y)),
            Point::new(high.x.max(p.x), high.y.max(p.y)),
        ));
    };
    let mut from = Point::new(0.0, 0.0);
    for command in &path.commands {
        let [a, b, to] = match *command {
            PathCommand::MoveTo(p) | PathCommand::LineTo(p) => {
                take(p);
                from = p;
                continue;
            }
            PathCommand::QuadTo(c, p) => {
                let third = |end: Point| {
                    let toward = |e: f32, c: f32| e + (c - e) * 2.0 / 3.0;
                    Point::new(toward(end.x, c.x), toward(end.y, c.y))
                };
                [third(from), third(p), p]
            }
            PathCommand::CubicTo(a, b, p) => [a, b, p],
            PathCommand::Close => continue,
        };
        take(to);
        let turns_x = turns([from.x, a.x, b.x, to.x]);
        let turns_y = turns([from.y, a.y, b.y, to.y]);
        for t in turns_x.into_iter().chain(turns_y).flatten() {
            let u = 1.0 - t;
            let at = |f: f32, a: f32, b: f32, to: f32| {
                u * u * u * f + 3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t * to
            };
            take(Point::new(
                at(from.x, a.x, b.x, to.x),
                at(from.y, a.y, b.y, to.y),
            ));
        }
        from = to;
    }
    span.map(|(low, high)| Rect::new(low.x, low.y, high.x - low.x, high.y - low.y))
}

/// Where a cubic turns back on one axis, as parts of its way.
fn turns([p0, p1, p2, p3]: [f32; 4]) -> [Option<f32>; 2] {
    let a = p3 - p0 + 3.0 * (p1 - p2);
    let b = 2.0 * (p0 - 2.0 * p1 + p2);
    let c = p1 - p0;
    let inside = |t: f32| (t > 0.0 && t < 1.0).then_some(t);
    let root = sqrt(b * b - 4.0 * a * c);
    // the form that holds when `a` goes to 0; no real root is NaN, which is not inside
    let q = -0.5 * (b + if b < 0.0 { -root } else { root });
    [inside(q / a), inside(c / q)]
}

#[cfg(test)]
mod tests {
    use super::super::VectorImage;
    use super::*;
    use crate::CpuRasterizer;
    use crate::vector::parse_path_data;

    const STOPS: &str = "<stop stop-color='red'/><stop offset='100%' stop-color='blue'/>";

    /// A 32 pixel picture of the elements in a 32 unit view box, over nothing.
    fn drawn(elements: &str, current: Color) -> Vec<[u8; 4]> {
        let svg = format!("<svg viewBox='0 0 32 32'>{elements}</svg>");
        let image = VectorImage::parse(&svg).unwrap();
        let place = Rect::new(0.0, 0.0, 32.0, 32.0);
        let pixels = CpuRasterizer::offscreen((32, 32), 1.0, |ctx| image.draw(ctx, place, current));
        pixels.unwrap().rgba.as_chunks::<4>().0.to_vec()
    }

    fn black(elements: &str) -> Vec<[u8; 4]> {
        drawn(elements, Color::rgb(0, 0, 0))
    }

    #[test]
    fn a_gradient_spans_the_shape_and_may_come_after_it() {
        let row = black(&format!(
            "<rect x='8' width='16' height='32' fill='url(#a)'/>\
             <linearGradient id='a'>{STOPS}</linearGradient>"
        ));
        assert_eq!((row[7][3], row[24][3]), (0, 0));
        assert!(row[8][0] > 230 && row[8][2] < 25, "{:?}", row[8]);
        assert!(row[23][2] > 230 && row[23][0] < 25, "{:?}", row[23]);
    }

    #[test]
    fn box_and_user_units_place_the_same_gradient() {
        let placed = "gradientTransform='translate(4 4) scale(16 8)'";
        for (kind, boxed, user) in [
            ("linear", "x1='25%' y2='1'", "x1='.25' y1='0' x2='1' y2='1'"),
            ("radial", "fx='.25'", "cx='.5' cy='.5' r='.5' fx='.25'"),
        ] {
            let shape = "<g transform='rotate(20) scale(1.2)'>\
                         <rect x='4' y='4' width='16' height='8' fill='url(#a)'/></g>";
            let with = |attrs: &str| {
                black(&format!(
                    "<{kind}Gradient id='a' {attrs}>{STOPS}</{kind}Gradient>{shape}"
                ))
            };
            let user = with(&format!("gradientUnits='userSpaceOnUse' {placed} {user}"));
            assert_eq!(with(boxed), user, "{kind}");
        }
    }

    #[test]
    fn attributes_and_stops_come_from_the_gradient_referred_to() {
        let rect = "<rect width='32' height='32' fill='url(#a)'/>";
        let whole = black(&format!(
            "<linearGradient id='a' x2='.5' spreadMethod='reflect'>{STOPS}</linearGradient>{rect}"
        ));
        let split = black(&format!(
            "<linearGradient id='a' xlink:href='#b' x2='.5'/>\
             <linearGradient id='b' href='#c' x2='1' spreadMethod='reflect'/>\
             <linearGradient id='c'>{STOPS}</linearGradient>{rect}"
        ));
        assert_eq!(whole, split);
        // a loop ends, and paints nothing without stops
        let looped = black(&format!(
            "<linearGradient id='a' href='#b'/><linearGradient id='b' href='#a'/>{rect}"
        ));
        assert!(looped.iter().all(|pixel| pixel[3] == 0));
    }

    #[test]
    fn a_reference_to_nothing_falls_back_or_is_an_error() {
        let rect = |fill| {
            format!("<svg viewBox='0 0 9 9'><rect width='9' height='9' fill='{fill}'/></svg>")
        };
        assert!(VectorImage::parse(&rect("url(#a)")).is_err());
        assert!(VectorImage::parse_approximate(&rect("url(#a)")).is_ok());
        let green = black("<rect width='32' height='32' fill='url(#a) lime'/>");
        assert_eq!(green[40], [0, 255, 0, 255]);
    }

    #[test]
    fn a_gradient_without_size_is_its_last_colour() {
        for gradient in [
            format!("<linearGradient id='a' x2='0'>{STOPS}</linearGradient>"),
            format!("<radialGradient id='a' r='0'>{STOPS}</radialGradient>"),
        ] {
            let all = black(&format!(
                "{gradient}<rect width='32' height='32' fill='url(#a)'/>"
            ));
            assert!(all.iter().all(|pixel| *pixel == [0, 0, 255, 255]));
        }
    }

    #[test]
    fn stops_take_the_drawing_colour_and_opacity_folds_in() {
        let svg = "<linearGradient id='a'><stop stop-color='currentColor' stop-opacity='.5'/>\
                   <stop offset='1' stop-color='currentColor' stop-opacity='.5'/></linearGradient>\
                   <rect width='32' height='32' fill='url(#a)' fill-opacity='.5'/>";
        let green = drawn(svg, Color::rgb(0, 255, 0));
        assert!(
            green[40][1] == 255 && green[40][3].abs_diff(64) <= 1,
            "{:?}",
            green[40]
        );
    }

    #[test]
    fn a_curve_fills_a_smaller_box_than_its_control_points() {
        let path = parse_path_data("M0 0 Q5 10 10 0").unwrap();
        let tight = tight_bounds(&path).unwrap();
        assert!(
            (tight.height - 5.0).abs() < 1e-4 && tight.width == 10.0,
            "{tight:?}"
        );
    }
}
