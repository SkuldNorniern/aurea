//! `loca` and `glyf`: TrueType outlines.
//!
//! Points are read straight from the bytes as they are drawn; nothing is buffered.

use crate::data::Data;

/// A glyph's outline data and where each glyph's record starts.
#[derive(Clone, Copy, Debug)]
pub struct Glyf<'a> {
    loca: Data<'a>,
    glyf: Data<'a>,
    long: bool,
    count: u16,
}

/// One record of the `glyf` table.
#[derive(Clone, Copy, Debug)]
pub enum Glyph<'a> {
    /// Contours of points.
    Simple(Simple<'a>),
    /// Other glyphs placed and transformed.
    Composite(Components<'a>),
}

impl<'a> Glyf<'a> {
    pub(crate) fn new(loca: Data<'a>, glyf: Data<'a>, long: bool, count: u16) -> Self {
        Self {
            loca,
            glyf,
            long,
            count,
        }
    }

    /// The record of `glyph`: `Ok(None)` for a glyph with no outline, such as a space; `Err` when
    /// the record is out of range or malformed.
    pub fn glyph(&self, glyph: u16) -> Result<Option<Glyph<'a>>, Malformed> {
        let Some(data) = self.record(glyph)? else {
            return Ok(None);
        };
        let contours = data.i16(0).ok_or(Malformed)?;
        match usize::try_from(contours) {
            Ok(0) => Ok(None),
            Ok(n) => Simple::new(data, n).map(|s| Some(Glyph::Simple(s))),
            Err(_) => Ok(Some(Glyph::Composite(Components {
                data,
                at: 10,
                done: false,
            }))),
        }
    }

    /// The bounds `glyph` declares, `[x min, y min, x max, y max]` in design units; `None` for a
    /// glyph with no outline.
    pub fn bounds(&self, glyph: u16) -> Result<Option<[i16; 4]>, Malformed> {
        let Some(data) = self.record(glyph)? else {
            return Ok(None);
        };
        let read = |at| data.i16(at).ok_or(Malformed);
        Ok(Some([read(2)?, read(4)?, read(6)?, read(8)?]))
    }

    /// The bytes of `glyph`'s record, `None` when it is empty.
    fn record(&self, glyph: u16) -> Result<Option<Data<'a>>, Malformed> {
        if glyph >= self.count {
            return Err(Malformed);
        }
        let g = usize::from(glyph);
        let (start, end) = if self.long {
            (self.loca.offset32(g * 4), self.loca.offset32(g * 4 + 4))
        } else {
            let half = |at| self.loca.u16_usize(at).map(|v| v * 2);
            (half(g * 2), half(g * 2 + 2))
        };
        let (start, end) = start.zip(end).ok_or(Malformed)?;
        if end <= start {
            return Ok(None);
        }
        self.glyf
            .slice(start, end - start)
            .filter(|d| d.len() >= 10)
            .map(Some)
            .ok_or(Malformed)
    }
}

/// A record that can't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

/// Point flags.
const ON_CURVE: u8 = 0x01;
const X_SHORT: u8 = 0x02;
const Y_SHORT: u8 = 0x04;
const REPEAT: u8 = 0x08;
const X_SAME_OR_POSITIVE: u8 = 0x10;
const Y_SAME_OR_POSITIVE: u8 = 0x20;

/// A simple glyph: contour ends, and where its flags and coordinates start.
#[derive(Clone, Copy, Debug)]
pub struct Simple<'a> {
    data: Data<'a>,
    contours: usize,
    points: usize,
    flags: usize,
    xs: usize,
    ys: usize,
}

impl<'a> Simple<'a> {
    fn new(data: Data<'a>, contours: usize) -> Result<Self, Malformed> {
        let ends = 10;
        let last = data.u16_usize(ends + (contours - 1) * 2).ok_or(Malformed)?;
        let points = last + 1;
        let instructions = data.u16_usize(ends + contours * 2).ok_or(Malformed)?;
        let flags = ends + contours * 2 + 2 + instructions;
        // One pass over the flags finds where the x and y arrays start.
        let (mut at, mut seen, mut x_len) = (flags, 0, 0);
        while seen < points {
            let flag = data.u8(at).ok_or(Malformed)?;
            at += 1;
            let mut times = 1;
            if flag & REPEAT != 0 {
                times += usize::from(data.u8(at).ok_or(Malformed)?);
                at += 1;
            }
            let size = if flag & X_SHORT != 0 {
                1
            } else if flag & X_SAME_OR_POSITIVE != 0 {
                0
            } else {
                2
            };
            x_len += size * times.min(points - seen);
            seen += times;
        }
        Ok(Self {
            data,
            contours,
            points,
            flags,
            xs: at,
            ys: at + x_len,
        })
    }

    /// How many contours the glyph has.
    pub fn contour_count(&self) -> usize {
        self.contours
    }

    /// How many points the glyph has.
    pub fn point_count(&self) -> usize {
        self.points
    }

    /// The index of the last point of `contour`.
    pub fn contour_end(&self, contour: usize) -> Option<usize> {
        self.data.u16_usize(10 + contour * 2)
    }

    /// Every point in order.
    pub fn points(&self) -> Points<'a> {
        Points {
            data: self.data,
            left: self.points,
            flags: self.flags,
            xs: self.xs,
            ys: self.ys,
            flag: 0,
            repeat: 0,
            x: 0,
            y: 0,
        }
    }
}

/// A point of a simple glyph, in design units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    /// Across.
    pub x: i32,
    /// Up.
    pub y: i32,
    /// Whether the outline passes through it, rather than it pulling a curve.
    pub on_curve: bool,
}

/// The points of a simple glyph, read as they are needed.
#[derive(Clone, Copy, Debug)]
pub struct Points<'a> {
    data: Data<'a>,
    left: usize,
    flags: usize,
    xs: usize,
    ys: usize,
    flag: u8,
    repeat: u8,
    x: i32,
    y: i32,
}

impl Points<'_> {
    /// Point `n` from here, leaving `self` where it is.
    pub fn nth_copy(&self, n: usize) -> Option<Point> {
        let mut ahead = *self;
        ahead.nth(n)
    }

    fn delta(&mut self, short: u8, same: u8, x_axis: bool) -> Option<i32> {
        let at = if x_axis { &mut self.xs } else { &mut self.ys };
        if self.flag & short != 0 {
            let v = i32::from(self.data.u8(*at)?);
            *at += 1;
            Some(if self.flag & same != 0 { v } else { -v })
        } else if self.flag & same != 0 {
            Some(0)
        } else {
            let v = i32::from(self.data.i16(*at)?);
            *at += 2;
            Some(v)
        }
    }
}

impl Iterator for Points<'_> {
    type Item = Point;

    fn next(&mut self) -> Option<Point> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        if self.repeat > 0 {
            self.repeat -= 1;
        } else {
            self.flag = self.data.u8(self.flags)?;
            self.flags += 1;
            if self.flag & REPEAT != 0 {
                self.repeat = self.data.u8(self.flags)?;
                self.flags += 1;
            }
        }
        self.x += self.delta(X_SHORT, X_SAME_OR_POSITIVE, true)?;
        self.y += self.delta(Y_SHORT, Y_SAME_OR_POSITIVE, false)?;
        Some(Point {
            x: self.x,
            y: self.y,
            on_curve: self.flag & ON_CURVE != 0,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left))
    }
}

/// Component flags.
const WORDS: u16 = 0x0001;
const XY_VALUES: u16 = 0x0002;
const SCALE: u16 = 0x0008;
const MORE: u16 = 0x0020;
const XY_SCALE: u16 = 0x0040;
const TWO_BY_TWO: u16 = 0x0080;
const USE_MY_METRICS: u16 = 0x0200;
const SCALED_OFFSET: u16 = 0x0800;
const UNSCALED_OFFSET: u16 = 0x1000;

/// How a component sits in its composite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// Moved by this offset in design units.
    Offset(f32, f32),
    /// Moved so the composite's point `.0` (counted over the components before) meets the
    /// component's point `.1`.
    Anchor(u16, u16),
}

/// One component of a composite glyph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Component {
    /// The glyph placed.
    pub glyph: u16,
    /// The 2x2 matrix, `[xx, yx, xy, yy]`: x' = xx·x + xy·y, y' = yx·x + yy·y.
    pub matrix: [f32; 4],
    /// Where it goes.
    pub placement: Placement,
    /// Whether the offset is scaled by the matrix too.
    pub scaled_offset: bool,
    /// Whether the composite takes this component's metrics and origin.
    pub use_my_metrics: bool,
}

/// The components of a composite glyph, read as they are needed.
#[derive(Clone, Copy, Debug)]
pub struct Components<'a> {
    data: Data<'a>,
    at: usize,
    done: bool,
}

impl Components<'_> {
    fn read(&mut self) -> Option<Component> {
        let flags = self.data.u16(self.at)?;
        let glyph = self.data.u16(self.at + 2)?;
        let (placement, at) = arguments(self.data, flags, self.at + 4)?;
        let (matrix, at) = matrix(self.data, flags, at)?;
        self.at = at;
        self.done = flags & MORE == 0;
        Some(Component {
            glyph,
            matrix,
            placement,
            scaled_offset: flags & SCALED_OFFSET != 0 && flags & UNSCALED_OFFSET == 0,
            use_my_metrics: flags & USE_MY_METRICS != 0,
        })
    }
}

/// The two arguments at `at`: signed offsets, or unsigned point numbers to anchor. Gives where the
/// record goes on.
fn arguments(d: Data, flags: u16, at: usize) -> Option<(Placement, usize)> {
    let offsets = flags & XY_VALUES != 0;
    if flags & WORDS != 0 {
        let placement = if offsets {
            Placement::Offset(f32::from(d.i16(at)?), f32::from(d.i16(at + 2)?))
        } else {
            Placement::Anchor(d.u16(at)?, d.u16(at + 2)?)
        };
        return Some((placement, at + 4));
    }
    let (a, b) = (d.u8(at)?, d.u8(at + 1)?);
    let placement = if offsets {
        let signed = |v: u8| f32::from(i8::from_be_bytes([v]));
        Placement::Offset(signed(a), signed(b))
    } else {
        Placement::Anchor(u16::from(a), u16::from(b))
    };
    Some((placement, at + 2))
}

/// The component's 2x2 matrix at `at` in F2Dot14, or the identity. Gives where the record goes on.
fn matrix(d: Data, flags: u16, at: usize) -> Option<([f32; 4], usize)> {
    let f2dot14 = |at: usize| d.i16(at).map(|v| f32::from(v) / 16384.0);
    if flags & SCALE != 0 {
        let s = f2dot14(at)?;
        Some(([s, 0.0, 0.0, s], at + 2))
    } else if flags & XY_SCALE != 0 {
        Some(([f2dot14(at)?, 0.0, 0.0, f2dot14(at + 2)?], at + 4))
    } else if flags & TWO_BY_TWO != 0 {
        let m = [
            f2dot14(at)?,
            f2dot14(at + 2)?,
            f2dot14(at + 4)?,
            f2dot14(at + 6)?,
        ];
        Some((m, at + 8))
    } else {
        Some(([1.0, 0.0, 0.0, 1.0], at))
    }
}

impl Iterator for Components<'_> {
    type Item = Component;

    fn next(&mut self) -> Option<Component> {
        if self.done {
            return None;
        }
        let read = self.read();
        if read.is_none() {
            self.done = true;
        }
        read
    }
}
