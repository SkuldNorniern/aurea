//! `gvar`: how TrueType points move across a variable font's design space.
//!
//! Most users want [`Outlines::draw_at`](crate::Outlines::draw_at), which does all of this. This
//! is the low level part, it needs no allocation so it works without `alloc` too.
//!
//! A glyph's deltas are summed over its tuples into a buffer the caller gives, one slot per point
//! and four more for the phantom points. A tuple that lists some points only has the others in each
//! contour inferred from their neighbours (IUP), in simple glyphs.
//!
//! ```
//! use aurea_font::table::gvar::{Gvar, Scratch, Shape};
//!
//! /// Moves a simple glyph's `points` (phantoms last) to `coords`, up to 64 points.
//! fn vary(gvar: &Gvar, glyph: u16, coords: &[i16], points: &mut [(f32, f32)], ends: &[usize]) {
//!     let n = points.len();
//!     if n > 64 {
//!         return;
//!     }
//!     let mut out = [(0.0, 0.0); 64];
//!     let (mut deltas, mut touched) = ([(0.0, 0.0); 64], [false; 64]);
//!     let mut scratch = Scratch { deltas: &mut deltas, touched: &mut touched };
//!     let shape = Shape { points, ends };
//!     if gvar.deltas(glyph, coords, shape, &mut out[..n], &mut scratch) == Some(true) {
//!         for (p, d) in points.iter_mut().zip(&out) {
//!             p.0 += d.0;
//!             p.1 += d.1;
//!         }
//!     }
//! }
//! ```

use crate::data::Data;
use crate::table::variation::Tuples;
use crate::table::variation::packed::{self, Deltas, Points};

const LONG_OFFSETS: u16 = 1;
const SHARED_POINTS: u16 = 0x8000;
const COUNT_MASK: u16 = 0x0fff;

/// The glyph variations table.
#[derive(Clone, Copy, Debug)]
pub struct Gvar<'a> {
    axis_count: usize,
    shared: Data<'a>,
    offsets: Data<'a>,
    long: bool,
    data: Data<'a>,
    glyph_count: u16,
}

/// A glyph's original points and contours, which inferred deltas follow.
#[derive(Clone, Copy, Debug)]
pub struct Shape<'s> {
    /// Point positions in design units, then the four phantom points: origin at
    /// `(x_min - lsb, 0)`, advance at origin plus advance width, then two at `(0, 0)`. A
    /// composite's points are its component offsets, `(0, 0)` for an anchored one.
    pub points: &'s [(f32, f32)],
    /// The last point of each contour, counted from the glyph's first point. Empty for a
    /// composite, which infers nothing.
    pub ends: &'s [usize],
}

/// Work buffers for one tuple at a time, each at least as long as the points. What they hold
/// after a call means nothing, reuse them freely.
#[derive(Debug)]
pub struct Scratch<'s> {
    /// The tuple's deltas.
    pub deltas: &'s mut [(f32, f32)],
    /// Which points the tuple names.
    pub touched: &'s mut [bool],
}

impl<'a> Gvar<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        let axis_count = data.u16_usize(4)?;
        let shared_count = data.u16_usize(6)?;
        let shared = data.slice(data.offset32(8)?, shared_count * axis_count * 2)?;
        let glyph_count = data.u16(12)?;
        let long = data.u16(14)? & LONG_OFFSETS != 0;
        let offsets = data.from(20)?;
        Some(Self {
            axis_count,
            shared,
            offsets,
            long,
            data: data.from(data.offset32(16)?)?,
            glyph_count,
        })
    }

    /// How many axes the deltas are given for.
    pub fn axis_count(&self) -> usize {
        self.axis_count
    }

    /// The variation data of `glyph`, `None` when it has none.
    fn glyph_data(&self, glyph: u16) -> Option<Data<'a>> {
        if glyph >= self.glyph_count {
            return None;
        }
        let g = usize::from(glyph);
        let (start, end) = if self.long {
            (
                self.offsets.offset32(g * 4)?,
                self.offsets.offset32(g * 4 + 4)?,
            )
        } else {
            (
                self.offsets.u16_usize(g * 2)? * 2,
                self.offsets.u16_usize(g * 2 + 2)? * 2,
            )
        };
        (end > start).then(|| self.data.slice(start, end - start))?
    }

    /// Adds `glyph`'s deltas at `coords` into `out`, one per point of `shape`. `out` is added to,
    /// not cleared, so zero it first. `coords` are normalized F2Dot14, as for
    /// [`Outlines::draw_at`](crate::Outlines::draw_at). Axes past `coords` are at the default.
    ///
    /// Gives `Some(false)` when the glyph has no variation data and `out` is untouched, `None`
    /// when the data can't be read or a buffer is shorter than `shape.points`.
    ///
    /// Deltas come out exact. FreeType rounds a composite's to whole units, half up, before
    /// moving its components, do that too to match it.
    pub fn deltas(
        &self,
        glyph: u16,
        coords: &[i16],
        shape: Shape,
        out: &mut [(f32, f32)],
        scratch: &mut Scratch,
    ) -> Option<bool> {
        let Some(data) = self.glyph_data(glyph) else {
            return Some(false);
        };
        let n = shape.points.len();
        if out.len() < n || scratch.deltas.len() < n || scratch.touched.len() < n {
            return None;
        }
        let header = data.u16(0)?;
        let serialized = data.bytes().get(data.u16_usize(2)?..)?;
        let (shared, serialized) = if header & SHARED_POINTS != 0 {
            let (points, rest) = packed::points(serialized)?;
            (Some(points), rest)
        } else {
            (None, serialized)
        };
        let count = usize::from(header & COUNT_MASK);
        let tuples = Tuples::new(
            coords,
            self.axis_count,
            self.shared,
            data.from(4)?,
            serialized,
            count,
        );
        for tuple in tuples {
            let (points, bytes) = if tuple.private_points {
                packed::points(tuple.data)?
            } else {
                (shared?, tuple.data)
            };
            apply(tuple.scalar, points, bytes, shape, out, scratch)?;
        }
        Some(true)
    }
}

/// Adds one tuple's deltas, scaled, into `out`.
fn apply(
    scalar: f32,
    points: Points,
    bytes: &[u8],
    shape: Shape,
    out: &mut [(f32, f32)],
    scratch: &mut Scratch,
) -> Option<()> {
    let n = shape.points.len();
    match points {
        Points::All => {
            let ys = packed::add_scaled::<false>(bytes, &mut out[..n], scalar)?;
            packed::add_scaled::<true>(ys, &mut out[..n], scalar)?;
        }
        Points::Listed(listed) => {
            let (xs, ys) = packed::split_deltas(bytes, listed.len())?;
            let deltas = &mut scratch.deltas[..n];
            let touched = &mut scratch.touched[..n];
            deltas.fill((0.0, 0.0));
            touched.fill(false);
            for ((p, dx), dy) in listed.zip(Deltas::new(xs)).zip(Deltas::new(ys)) {
                let p = usize::from(p);
                if p < n {
                    deltas[p] = (to_f32(dx), to_f32(dy));
                    touched[p] = true;
                }
            }
            let mut start = 0;
            for &end in shape.ends {
                if end < start || end >= n {
                    return None;
                }
                infer(
                    &shape.points[start..=end],
                    &mut deltas[start..=end],
                    &touched[start..=end],
                );
                start = end + 1;
            }
            for (o, d) in out[..n].iter_mut().zip(deltas.iter()) {
                o.0 += d.0 * scalar;
                o.1 += d.1 * scalar;
            }
        }
    }
    Some(())
}

/// Deltas are 32-bit at most and small in practice; f32 holds every one a font uses.
fn to_f32(v: i32) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let v = v as f32;
    v
}

/// Fills the untouched points of one contour from the touched ones around them: one touched
/// point moves the whole contour, more interpolate between each pair.
fn infer(points: &[(f32, f32)], deltas: &mut [(f32, f32)], touched: &[bool]) {
    let Some(first) = touched.iter().position(|&t| t) else {
        return;
    };
    let len = points.len();
    let mut prev = first;
    loop {
        // the next touched point after prev, around the contour
        let next = (1..=len)
            .map(|k| (prev + k) % len)
            .find(|&i| touched[i])
            .unwrap_or(prev);
        let mut i = (prev + 1) % len;
        while i != next {
            deltas[i] = (
                between(
                    points[i].0,
                    points[prev].0,
                    points[next].0,
                    deltas[prev].0,
                    deltas[next].0,
                ),
                between(
                    points[i].1,
                    points[prev].1,
                    points[next].1,
                    deltas[prev].1,
                    deltas[next].1,
                ),
            );
            i = (i + 1) % len;
        }
        if next <= prev || next == first {
            break;
        }
        prev = next;
    }
}

/// One coordinate's delta at `v`, between references at `a` and `b` moved by `da` and `db`.
fn between(v: f32, a: f32, b: f32, da: f32, db: f32) -> f32 {
    if a == b {
        return if da == db { da } else { 0.0 };
    }
    let ((lo, dlo), (hi, dhi)) = if a < b {
        ((a, da), (b, db))
    } else {
        ((b, db), (a, da))
    };
    if v <= lo {
        dlo
    } else if v >= hi {
        dhi
    } else {
        dlo + (v - lo) * (dhi - dlo) / (hi - lo)
    }
}

#[cfg(test)]
mod tests {
    use super::{between, infer};

    #[test]
    fn untouched_points_follow_their_neighbours() {
        // a square, corners 0 and 2 touched
        let points = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let mut deltas = [(2.0, 0.0), (0.0, 0.0), (4.0, 6.0), (0.0, 0.0)];
        infer(&points, &mut deltas, &[true, false, true, false]);
        assert_eq!(deltas, [(2.0, 0.0), (4.0, 0.0), (4.0, 6.0), (2.0, 6.0)]);
    }

    #[test]
    fn one_touched_point_moves_its_contour() {
        let points = [(0.0, 0.0), (5.0, 5.0), (9.0, 1.0)];
        let mut deltas = [(0.0, 0.0), (3.0, -1.0), (0.0, 0.0)];
        infer(&points, &mut deltas, &[false, true, false]);
        assert_eq!(deltas, [(3.0, -1.0); 3]);
    }

    #[test]
    fn between_interpolates_inside_and_clamps_outside() {
        assert_eq!(between(5.0, 0.0, 10.0, 0.0, 10.0), 5.0);
        assert_eq!(between(-1.0, 0.0, 10.0, 1.0, 10.0), 1.0);
        assert_eq!(between(12.0, 10.0, 0.0, 3.0, 1.0), 3.0);
        assert_eq!(between(4.0, 4.0, 4.0, 2.0, 3.0), 0.0);
    }
}
