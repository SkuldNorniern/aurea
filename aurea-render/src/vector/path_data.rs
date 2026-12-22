//! SVG path data (`d="M 2 2 L 22 22 ..."`) into a [`Path`].

use core::error::Error;
use core::fmt::{Display, Formatter, Result as FmtResult};
use core::str::from_utf8;

use aurea_raster::geometry::arc::Arc;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;

/// Why some SVG text didn't parse, and the byte it stopped at.
///
/// ```
/// use aurea_render::vector::parse_path_data;
///
/// let error = parse_path_data("M 2 2 L x").unwrap_err();
/// assert_eq!(error.at, 8);
/// assert_eq!(error.to_string(), "svg: expected a number at byte 8");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SvgError {
    /// Byte offset where parsing stopped.
    pub at: usize,
    /// What went wrong.
    pub reason: &'static str,
}

impl Display for SvgError {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "svg: {} at byte {}", self.reason, self.at)
    }
}

impl Error for SvgError {}

/// Reads SVG path data into a path in the same coordinates. Fails with the byte where it stopped.
///
/// ```
/// use aurea_render::vector::parse_path_data;
///
/// let path = parse_path_data("M 2 2 L 22 22 Z").expect("path data");
/// assert!(!path.commands.is_empty());
/// assert!(parse_path_data("M 2 2 L x").is_err());
/// ```
pub fn parse_path_data(d: &str) -> Result<Path, SvgError> {
    let mut path = Path::new();
    append_path_data(d, &mut path)?;
    Ok(path)
}

/// Like [`parse_path_data`], adding to `path`.
///
/// ```
/// use aurea_render::PathCommand;
/// use aurea_render::vector::{append_path_data, parse_path_data};
///
/// let mut path = parse_path_data("M 0 0 L 10 0").expect("path data");
/// let before = path.commands.len();
/// append_path_data("L 10 10 Z", &mut path).expect("path data");
/// assert!(path.commands.len() > before);
/// assert!(matches!(path.commands.last(), Some(PathCommand::Close)));
/// ```
pub fn append_path_data(d: &str, path: &mut Path) -> Result<(), SvgError> {
    let mut r = Reader {
        s: d.as_bytes(),
        i: 0,
    };
    let mut pen = Pen::default();
    let mut command = None;
    loop {
        r.skip_separators();
        let Some(c) = r.peek() else {
            return Ok(());
        };
        if c.is_ascii_alphabetic() {
            r.i += 1;
            command = Some(c);
            if c == b'Z' || c == b'z' {
                pen.close(path);
                continue;
            }
        } else if command.is_none() {
            return Err(r.error("path data must start with a command"));
        }
        let Some(c) = command else {
            return Err(r.error("missing command"));
        };
        pen.step(c, &mut r, path)?;
        command = match c {
            b'M' => Some(b'L'),
            b'm' => Some(b'l'),
            other => Some(other),
        };
    }
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn error(&self, reason: &'static str) -> SvgError {
        SvgError { at: self.i, reason }
    }

    fn skip_separators(&mut self) {
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_whitespace() || c == b',')
        {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Result<f32, SvgError> {
        self.skip_separators();
        let start = self.i;
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.i += 1;
        }
        let mut dot = false;
        while let Some(c) = self.peek() {
            match c {
                b'0'..=b'9' => self.i += 1,
                b'.' if !dot => {
                    dot = true;
                    self.i += 1;
                }
                b'e' | b'E' if self.i > start => {
                    self.i += 1;
                    if matches!(self.peek(), Some(b'+' | b'-')) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
        from_utf8(&self.s[start..self.i])
            .ok()
            .and_then(|t| t.parse().ok())
            .ok_or(SvgError {
                at: start,
                reason: "expected a number",
            })
    }

    fn flag(&mut self) -> Result<bool, SvgError> {
        self.skip_separators();
        match self.peek() {
            Some(b'0') => {
                self.i += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.i += 1;
                Ok(true)
            }
            _ => Err(self.error("expected an arc flag")),
        }
    }

    fn point(&mut self) -> Result<Point, SvgError> {
        Ok(Point::new(self.number()?, self.number()?))
    }
}

#[derive(Default)]
struct Pen {
    at: Point,
    start: Point,
    last_cubic: Option<Point>,
    last_quad: Option<Point>,
    open: bool,
}

impl Pen {
    fn close(&mut self, path: &mut Path) {
        if self.open {
            path.commands.push(PathCommand::Close);
        }
        self.at = self.start;
        self.open = false;
        self.last_cubic = None;
        self.last_quad = None;
    }

    fn step(&mut self, c: u8, r: &mut Reader<'_>, path: &mut Path) -> Result<(), SvgError> {
        let relative = c.is_ascii_lowercase();
        let origin = if relative {
            self.at
        } else {
            Point::new(0.0, 0.0)
        };
        let abs = |p: Point| Point::new(p.x + origin.x, p.y + origin.y);
        let (mut cubic, mut quad) = (None, None);
        match c.to_ascii_uppercase() {
            b'M' => {
                let p = abs(r.point()?);
                path.commands.push(PathCommand::MoveTo(p));
                self.at = p;
                self.start = p;
                self.open = true;
            }
            b'L' => self.line(abs(r.point()?), path),
            b'H' => {
                let x = r.number()? + origin.x;
                self.line(Point::new(x, self.at.y), path);
            }
            b'V' => {
                let y = r.number()? + origin.y;
                self.line(Point::new(self.at.x, y), path);
            }
            b'C' => {
                let (c1, c2, p) = (abs(r.point()?), abs(r.point()?), abs(r.point()?));
                self.cubic(c1, c2, p, path);
                cubic = Some(c2);
            }
            b'S' => {
                let c1 = reflect(self.last_cubic, self.at);
                let (c2, p) = (abs(r.point()?), abs(r.point()?));
                self.cubic(c1, c2, p, path);
                cubic = Some(c2);
            }
            b'Q' => {
                let (q, p) = (abs(r.point()?), abs(r.point()?));
                self.quad(q, p, path);
                quad = Some(q);
            }
            b'T' => {
                let q = reflect(self.last_quad, self.at);
                let p = abs(r.point()?);
                self.quad(q, p, path);
                quad = Some(q);
            }
            b'A' => {
                let (rx, ry, rotation) = (r.number()?, r.number()?, r.number()?);
                let (large, sweep) = (r.flag()?, r.flag()?);
                let p = abs(r.point()?);
                let arc = Arc {
                    radii: (rx, ry),
                    rotation: rotation.to_radians(),
                    large,
                    sweep,
                };
                for (c1, c2, end) in arc.cubics(self.at, p) {
                    self.cubic(c1, c2, end, path);
                }
                self.at = p;
            }
            _ => return Err(r.error("unknown path command")),
        }
        self.last_cubic = cubic;
        self.last_quad = quad;
        Ok(())
    }

    fn begin(&mut self, path: &mut Path) {
        if !self.open {
            path.commands.push(PathCommand::MoveTo(self.at));
            self.start = self.at;
            self.open = true;
        }
    }

    fn line(&mut self, p: Point, path: &mut Path) {
        self.begin(path);
        path.commands.push(PathCommand::LineTo(p));
        self.at = p;
    }

    fn cubic(&mut self, c1: Point, c2: Point, p: Point, path: &mut Path) {
        self.begin(path);
        path.commands.push(PathCommand::CubicTo(c1, c2, p));
        self.at = p;
    }

    fn quad(&mut self, q: Point, p: Point, path: &mut Path) {
        self.begin(path);
        path.commands.push(PathCommand::QuadTo(q, p));
        self.at = p;
    }
}

fn reflect(control: Option<Point>, at: Point) -> Point {
    control.map_or(at, |c| Point::new(2.0 * at.x - c.x, 2.0 * at.y - c.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn absolute_and_relative_lines() {
        let p = parse_path_data("M2 2 L 10,2 l0 8 H2 v-8 z").unwrap();
        assert_eq!(p.commands.len(), 6);
        assert!(
            matches!(p.commands[2], PathCommand::LineTo(q) if close(q, Point::new(10.0, 10.0)))
        );
        assert!(matches!(p.commands[4], PathCommand::LineTo(q) if close(q, Point::new(2.0, 2.0))));
        assert!(matches!(p.commands[5], PathCommand::Close));
    }

    #[test]
    fn numbers_run_together() {
        let p = parse_path_data("M1-2.5.5 3e1,4 5").unwrap();
        assert!(matches!(p.commands[0], PathCommand::MoveTo(q) if close(q, Point::new(1.0, -2.5))));
        assert!(matches!(p.commands[1], PathCommand::LineTo(q) if close(q, Point::new(0.5, 30.0))));
        assert!(matches!(p.commands[2], PathCommand::LineTo(q) if close(q, Point::new(4.0, 5.0))));
    }

    #[test]
    fn smooth_curves_reflect_the_last_control() {
        let p = parse_path_data("M0 0 C 0 10 10 10 10 0 S 20 -10 20 0").unwrap();
        let PathCommand::CubicTo(c1, _, _) = p.commands[2] else {
            panic!("expected a cubic");
        };
        assert!(close(c1, Point::new(10.0, -10.0)));
    }

    #[test]
    fn a_half_circle_arc_passes_through_its_far_point() {
        let p = parse_path_data("M0 0 A10 10 0 0 1 20 0").unwrap();
        let ends: Vec<Point> = p
            .commands
            .iter()
            .filter_map(|c| match c {
                PathCommand::CubicTo(_, _, e) => Some(*e),
                _ => None,
            })
            .collect();
        assert_eq!(ends.len(), 2);
        assert!(close(ends[0], Point::new(10.0, -10.0)), "{:?}", ends[0]);
        assert!(close(ends[1], Point::new(20.0, 0.0)));
    }

    #[test]
    fn arc_flags_may_touch() {
        assert!(parse_path_data("M0 0a5 5 0 1120 0").is_ok());
    }

    #[test]
    fn errors_say_where() {
        let e = parse_path_data("M0 0 L x").unwrap_err();
        assert_eq!(e.at, 7);
        assert!(parse_path_data("10 10").is_err());
    }
}
