//! Type 2 charstrings (TN 5177): a stack machine whose operators draw relative to the pen. Hints
//! are counted only to skip their mask bytes; the outline is drawn unhinted.

use crate::data::Data;
use crate::outline::{OutlineError, Pen};

use super::{Cff, Index};

/// Type 2 programs hold at most 48 operands at once.
const STACK: usize = 48;
/// Subroutines may nest 10 deep.
const MAX_CALLS: u8 = 10;

/// Draws `glyph` of `cff` into `pen` at `size` pixels per em. Its FontMatrix takes units to the
/// em; a font with none takes `units_per_em`, as FreeType does.
pub(crate) fn draw(
    cff: &Cff,
    glyph: u16,
    size: f32,
    units_per_em: u16,
    pen: &mut impl Pen,
) -> Result<(), OutlineError> {
    let (program, local, matrix) = cff.glyph(glyph).ok_or(OutlineError::NoGlyph)?;
    let size = f64::from(size);
    let place = match matrix {
        Some(m) => m.map(|v| v * size),
        None if units_per_em == 0 => [0.0; 6],
        None => {
            let scale = size / f64::from(units_per_em);
            [scale, 0.0, 0.0, scale, 0.0, 0.0]
        }
    };
    let global = cff.global_subrs();
    let mut machine = Machine {
        stack: [0.0; STACK],
        depth: 0,
        x: 0.0,
        y: 0.0,
        stems: 0,
        width_done: false,
        open: false,
        drawn: false,
        contour_start: (0.0, 0.0),
        held: None,
        place,
        global_bias: bias(global.len()),
        local_bias: bias(local.len()),
        global,
        local,
        pen,
    };
    machine.run(program, 0)?;
    machine.close();
    Ok(())
}

/// The number added to a subroutine operand, by how many subroutines there are.
fn bias(count: usize) -> i64 {
    if count < 1240 {
        107
    } else if count < 33900 {
        1131
    } else {
        32768
    }
}

struct Machine<'a, 'p, P> {
    stack: [f64; STACK],
    depth: usize,
    x: f64,
    y: f64,
    stems: usize,
    width_done: bool,
    open: bool,
    /// Whether the open contour has drawn anything, and so been given to the pen.
    drawn: bool,
    contour_start: (f64, f64),
    /// The end of the last line, drawn once the next command shows it isn't the closing one.
    held: Option<(f64, f64)>,
    /// Units to pixels: x' = a·x + c·y + e, y' = b·x + d·y + f.
    place: [f64; 6],
    global: Index<'a>,
    local: Index<'a>,
    global_bias: i64,
    local_bias: i64,
    pen: &'p mut P,
}

const MALFORMED: OutlineError = OutlineError::Malformed;

impl<P: Pen> Machine<'_, '_, P> {
    /// Runs `program`; gives whether it ended the glyph.
    fn run(&mut self, program: Data, calls: u8) -> Result<bool, OutlineError> {
        let bytes = program.bytes();
        let mut at = 0;
        while at < bytes.len() {
            let b0 = bytes[at];
            at += 1;
            let number = match b0 {
                28 => {
                    let v = bytes.get(at..at + 2).ok_or(MALFORMED)?;
                    at += 2;
                    Some(f64::from(i16::from_be_bytes([v[0], v[1]])))
                }
                32..=246 => Some(f64::from(i32::from(b0) - 139)),
                247..=250 => {
                    let b1 = i32::from(*bytes.get(at).ok_or(MALFORMED)?);
                    at += 1;
                    Some(f64::from((i32::from(b0) - 247) * 256 + b1 + 108))
                }
                251..=254 => {
                    let b1 = i32::from(*bytes.get(at).ok_or(MALFORMED)?);
                    at += 1;
                    Some(f64::from(-(i32::from(b0) - 251) * 256 - b1 - 108))
                }
                255 => {
                    let v = bytes.get(at..at + 4).ok_or(MALFORMED)?;
                    at += 4;
                    Some(f64::from(i32::from_be_bytes([v[0], v[1], v[2], v[3]])) / 65536.0)
                }
                _ => None,
            };
            if let Some(value) = number {
                *self.stack.get_mut(self.depth).ok_or(MALFORMED)? = value;
                self.depth += 1;
                continue;
            }
            let op = if b0 == 12 {
                let b1 = *bytes.get(at).ok_or(MALFORMED)?;
                at += 1;
                1200 + u16::from(b1)
            } else {
                u16::from(b0)
            };
            match op {
                10 | 29 => {
                    if calls >= MAX_CALLS || self.depth == 0 {
                        return Err(MALFORMED);
                    }
                    self.depth -= 1;
                    let (subrs, bias) = if op == 10 {
                        (self.local, self.local_bias)
                    } else {
                        (self.global, self.global_bias)
                    };
                    let index = usize::try_from(number_of(self.stack[self.depth]) + bias)
                        .map_err(|_| MALFORMED)?;
                    let subr = subrs.get(index).ok_or(MALFORMED)?;
                    if self.run(subr, calls + 1)? {
                        return Ok(true);
                    }
                }
                11 => return Ok(false),
                14 => {
                    self.width(self.depth % 2 == 1);
                    self.close();
                    return Ok(true);
                }
                19 | 20 => {
                    // a hint mask may carry the last vertical stems on the stack
                    self.width(self.depth % 2 == 1);
                    self.stems += self.depth / 2;
                    at += self.stems.div_ceil(8);
                    self.depth = 0;
                }
                _ => {
                    self.operator(op)?;
                    self.depth = 0;
                }
            }
        }
        Ok(false)
    }

    /// The first stack-clearing operator may carry the advance width first: drop it.
    fn width(&mut self, extra: bool) {
        if !self.width_done && extra && self.depth > 0 {
            self.stack.copy_within(1..self.depth, 0);
            self.depth -= 1;
        }
        self.width_done = true;
    }

    fn operator(&mut self, op: u16) -> Result<(), OutlineError> {
        let n = self.depth;
        match op {
            1 | 3 | 18 | 23 => {
                self.width(n % 2 == 1);
                self.stems += self.depth / 2;
            }
            21 => {
                self.width(n > 2);
                let a = self.args(2)?;
                self.move_by(a[0], a[1]);
            }
            22 => {
                self.width(n > 1);
                let a = self.args(1)?;
                self.move_by(a[0], 0.0);
            }
            4 => {
                self.width(n > 1);
                let a = self.args(1)?;
                self.move_by(0.0, a[0]);
            }
            5 => {
                for i in (0..n / 2 * 2).step_by(2) {
                    self.line_by(self.stack[i], self.stack[i + 1]);
                }
            }
            6 | 7 => {
                let mut horizontal = op == 6;
                for i in 0..n {
                    let d = self.stack[i];
                    if horizontal {
                        self.line_by(d, 0.0);
                    } else {
                        self.line_by(0.0, d);
                    }
                    horizontal = !horizontal;
                }
            }
            8 => {
                for i in (0..n / 6 * 6).step_by(6) {
                    self.curve_at(i);
                }
            }
            24 => {
                let curves = n.saturating_sub(2) / 6;
                for c in 0..curves {
                    self.curve_at(c * 6);
                }
                let i = curves * 6;
                if i + 2 <= n {
                    self.line_by(self.stack[i], self.stack[i + 1]);
                }
            }
            25 => {
                let lines = n.saturating_sub(6) / 2;
                for l in 0..lines {
                    self.line_by(self.stack[l * 2], self.stack[l * 2 + 1]);
                }
                if lines * 2 + 6 <= n {
                    self.curve_at(lines * 2);
                }
            }
            26 | 27 => self.straight_curves(op == 27),
            30 | 31 => self.turning_curves(op == 31),
            1234..=1237 => self.flex(op)?,
            // arithmetic and storage operators are deprecated and never drawn with; dropped
            _ => {}
        }
        Ok(())
    }

    fn args(&self, count: usize) -> Result<[f64; 2], OutlineError> {
        if self.depth < count {
            return Err(MALFORMED);
        }
        Ok([self.stack[0], if count > 1 { self.stack[1] } else { 0.0 }])
    }

    fn point(&self) -> (f32, f32) {
        self.scaled((self.x, self.y))
    }

    fn scaled(&self, (x, y): (f64, f64)) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.place;
        // pens take f32; outlines fit it many times over
        #[allow(clippy::cast_possible_truncation)]
        let point = ((a * x + c * y + e) as f32, (b * x + d * y + f) as f32);
        point
    }

    fn flush(&mut self) {
        if let Some(end) = self.held.take() {
            let (x, y) = self.scaled(end);
            self.pen.line_to(x, y);
        }
    }

    /// Ends the contour. A last line back to its start is left to `close`, and a contour that
    /// drew nothing never reaches the pen, as with FreeType.
    fn close(&mut self) {
        if self.open && self.drawn {
            if self.held == Some(self.contour_start) {
                self.held = None;
            }
            self.flush();
            self.pen.close();
        }
        self.open = false;
        self.drawn = false;
    }

    fn move_by(&mut self, dx: f64, dy: f64) {
        self.close();
        self.x += dx;
        self.y += dy;
        self.begin();
    }

    fn begin(&mut self) {
        self.contour_start = (self.x, self.y);
        self.open = true;
        self.drawn = false;
    }

    /// Before drawing: the move goes to the pen now. A contour drawn without a move starts
    /// where the pen is.
    fn start(&mut self) {
        if !self.open {
            self.begin();
        }
        if !self.drawn {
            let (x, y) = self.scaled(self.contour_start);
            self.pen.move_to(x, y);
            self.drawn = true;
        }
        self.flush();
    }

    /// A line that doesn't move draws nothing and is left out.
    fn line_by(&mut self, dx: f64, dy: f64) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.start();
        self.x += dx;
        self.y += dy;
        self.held = Some((self.x, self.y));
    }

    fn curve_by(&mut self, d: [f64; 6]) {
        self.start();
        let (x1, y1) = (self.x + d[0], self.y + d[1]);
        let (x2, y2) = (x1 + d[2], y1 + d[3]);
        self.x = x2 + d[4];
        self.y = y2 + d[5];
        let (a, b) = self.scaled((x1, y1));
        let (c, e) = self.scaled((x2, y2));
        let (x, y) = self.point();
        self.pen.cubic_to(a, b, c, e, x, y);
    }

    fn curve_at(&mut self, i: usize) {
        let s = &self.stack;
        let d = [s[i], s[i + 1], s[i + 2], s[i + 3], s[i + 4], s[i + 5]];
        self.curve_by(d);
    }

    /// `hhcurveto` (flat at both ends) or `vvcurveto` (upright): an odd count starts with the
    /// first curve's off-axis delta.
    fn straight_curves(&mut self, horizontal: bool) {
        let n = self.depth;
        let (mut i, mut first) = if n % 4 == 1 {
            (1, self.stack[0])
        } else {
            (0, 0.0)
        };
        while i + 4 <= n {
            let s = &self.stack;
            let d = if horizontal {
                [s[i], first, s[i + 1], s[i + 2], s[i + 3], 0.0]
            } else {
                [first, s[i], s[i + 1], s[i + 2], 0.0, s[i + 3]]
            };
            self.curve_by(d);
            first = 0.0;
            i += 4;
        }
    }

    /// `hvcurveto` or `vhcurveto`: curves turning between flat and upright, the last of them
    /// with an extra end delta when the count is odd.
    fn turning_curves(&mut self, horizontal_first: bool) {
        let n = self.depth;
        let mut horizontal = horizontal_first;
        let mut i = 0;
        while i + 4 <= n {
            let last = n - i == 5;
            let s = &self.stack;
            let extra = if last { s[i + 4] } else { 0.0 };
            let d = if horizontal {
                [s[i], 0.0, s[i + 1], s[i + 2], extra, s[i + 3]]
            } else {
                [0.0, s[i], s[i + 1], s[i + 2], s[i + 3], extra]
            };
            self.curve_by(d);
            i += if last { 5 } else { 4 };
            horizontal = !horizontal;
        }
    }

    /// The four flex operators, each two curves.
    fn flex(&mut self, op: u16) -> Result<(), OutlineError> {
        let s = self.stack;
        let need = match op {
            1235 => 13,
            1234 => 7,
            1236 => 9,
            _ => 11,
        };
        if self.depth < need {
            return Err(MALFORMED);
        }
        let (first, second) = match op {
            // flex: two curves, all twelve deltas given
            1235 => (
                [s[0], s[1], s[2], s[3], s[4], s[5]],
                [s[6], s[7], s[8], s[9], s[10], s[11]],
            ),
            // hflex: flat ends, the middle point is the only one off the line
            1234 => (
                [s[0], 0.0, s[1], s[2], s[3], 0.0],
                [s[4], 0.0, s[5], -s[2], s[6], 0.0],
            ),
            // hflex1: the curve comes back to the starting height
            1236 => (
                [s[0], s[1], s[2], s[3], s[4], 0.0],
                [s[5], 0.0, s[6], s[7], s[8], -(s[1] + s[3] + s[7])],
            ),
            // flex1: the last delta runs along whichever axis the curve moved further on
            _ => {
                let dx = s[0] + s[2] + s[4] + s[6] + s[8];
                let dy = s[1] + s[3] + s[5] + s[7] + s[9];
                let end = if dx.abs() > dy.abs() {
                    (s[10], -dy)
                } else {
                    (-dx, s[10])
                };
                (
                    [s[0], s[1], s[2], s[3], s[4], s[5]],
                    [s[6], s[7], s[8], s[9], end.0, end.1],
                )
            }
        };
        self.curve_by(first);
        self.curve_by(second);
        Ok(())
    }
}

/// A subroutine operand as a whole number.
fn number_of(v: f64) -> i64 {
    // index operands are whole in practice: a fraction truncates, a bad index fails the lookup
    #[allow(clippy::cast_possible_truncation)]
    let v = v as i64;
    v
}
