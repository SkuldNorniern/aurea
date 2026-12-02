//! TrueType outlines away from the default instance. Each glyph is loaded whole, its `gvar` deltas
//! added, then drawn: deltas need every point of a contour, and anchors need the varied points.

use alloc::vec::Vec;

use aurea_math::floor;

use super::{Affine, Flat, MAX_DEPTH, OutlineError, Pen, draw_contours, flat, point_count};
use crate::table::glyf::{Component, Components, Glyf, Glyph, Placement, Simple};
use crate::table::gvar::{Gvar, Scratch, Shape};
use crate::table::hmtx::Hmtx;

/// The four phantom points: origin, advance, and the two vertical ones, which nothing here reads.
type Phantoms = [(f32, f32); 4];

/// Buffers for [`Outlines::draw_with`](super::Outlines::draw_with). Kept from one draw to the
/// next, a draw allocates only when a glyph is bigger than any before.
///
/// Make one with `Memory::default()` and reuse it, per thread if you draw on many. It holds no
/// font data, so one works for every font. Default-instance draws don't touch it.
#[derive(Debug, Default)]
pub struct Memory {
    points: Vec<Flat>,
    ends: Vec<usize>,
    /// One glyph at a time: its original points, their deltas, and one tuple's deltas, in thirds.
    work: Vec<(f32, f32)>,
    touched: Vec<bool>,
    /// Component offset moves of the composites being loaded, innermost last.
    moves: Vec<(f32, f32)>,
}

/// A glyph being loaded, points in design units.
struct Loader<'a, 'c, 'm> {
    glyf: Glyf<'a>,
    hmtx: Option<Hmtx<'a>>,
    gvar: Gvar<'a>,
    coords: &'c [i16],
    m: &'m mut Memory,
}

/// Draws `glyph` at `coords` like the default instance draws it, in pixels at `scale` per unit.
pub(super) fn draw(
    (glyf, hmtx, gvar): (Glyf, Option<Hmtx>, Gvar),
    coords: &[i16],
    glyph: u16,
    scale: f32,
    memory: &mut Memory,
    pen: &mut impl Pen,
) -> Result<(), OutlineError> {
    // sized once: every point of the glyph, and one glyph's points and phantoms at a time
    let total = point_count(&glyf, glyph, 0)?;
    memory.points.clear();
    memory.ends.clear();
    memory.moves.clear();
    memory.points.reserve(total);
    memory.work.reserve((total + 4) * 3);
    memory.touched.reserve(total + 4);
    let mut loader = Loader {
        glyf,
        hmtx,
        gvar,
        coords,
        m: memory,
    };
    let phantoms = loader.load(glyph, 0)?;
    let shift = if hmtx.is_some() { -phantoms[0].0 } else { 0.0 };
    let at = |x: f32, y: f32| ((x + shift) * scale, y * scale);
    let m = &*loader.m;
    let ends = m.ends.iter().map(|&e| Some(e));
    draw_contours(m.points.iter().copied(), m.points.len(), ends, at, pen)
}

impl Loader<'_, '_, '_> {
    /// Appends `glyph`'s varied points and gives its varied phantom points.
    fn load(&mut self, glyph: u16, depth: u8) -> Result<Phantoms, OutlineError> {
        if depth > MAX_DEPTH {
            return Err(OutlineError::Malformed);
        }
        let phantoms = self.phantoms(glyph)?;
        match self
            .glyf
            .glyph(glyph)
            .map_err(|_| OutlineError::Malformed)?
        {
            None => {
                self.m.work.clear();
                self.m.work.extend_from_slice(&phantoms);
                self.vary(glyph, None)?;
                Ok(self.varied_phantoms(0))
            }
            Some(Glyph::Simple(simple)) => self.load_simple(glyph, &simple, phantoms),
            Some(Glyph::Composite(components)) => {
                self.load_composite(glyph, components, phantoms, depth)
            }
        }
    }

    fn load_simple(
        &mut self,
        glyph: u16,
        simple: &Simple,
        phantoms: Phantoms,
    ) -> Result<Phantoms, OutlineError> {
        let base = self.m.points.len();
        self.m.points.extend(simple.points().map(flat));
        let count = self.m.points.len() - base;
        if count != simple.point_count() {
            return Err(OutlineError::Malformed);
        }
        // contour ends go in relative to the glyph for the deltas, then move past `base`
        let first = self.m.ends.len();
        for c in 0..simple.contour_count() {
            let end = simple.contour_end(c).ok_or(OutlineError::Malformed)?;
            self.m.ends.push(end);
        }
        self.m.work.clear();
        self.m
            .work
            .extend(self.m.points[base..].iter().map(|p| (p.0, p.1)));
        self.m.work.extend_from_slice(&phantoms);
        self.vary(glyph, Some(first))?;
        for end in &mut self.m.ends[first..] {
            *end += base;
        }
        let deltas = &self.m.work[count + 4..];
        for (p, d) in self.m.points[base..].iter_mut().zip(deltas) {
            p.0 += d.0;
            p.1 += d.1;
        }
        Ok(self.varied_phantoms(count))
    }

    /// A composite's points are its components' offsets, which its deltas move.
    fn load_composite(
        &mut self,
        glyph: u16,
        components: Components,
        mut phantoms: Phantoms,
        depth: u8,
    ) -> Result<Phantoms, OutlineError> {
        self.m.work.clear();
        for c in components {
            self.m.work.push(match c.placement {
                Placement::Offset(dx, dy) => (dx, dy),
                Placement::Anchor(..) => (0.0, 0.0),
            });
        }
        let count = self.m.work.len();
        self.m.work.extend_from_slice(&phantoms);
        self.vary(glyph, None)?;
        // whole units like the offsets they move, halves up as in FreeType
        let up = |v: f32| floor(v + 0.5);
        let own = self.m.moves.len();
        let n = count + 4;
        self.m
            .moves
            .extend(self.m.work[n..n * 2].iter().map(|d| (up(d.0), up(d.1))));
        for (p, m) in phantoms.iter_mut().zip(&self.m.moves[own + count..]) {
            p.0 += m.0;
            p.1 += m.1;
        }
        let base = self.m.points.len();
        for (i, c) in components.enumerate() {
            let m = self.m.moves[own + i];
            let start = self.m.points.len();
            let theirs = self.load(c.glyph, depth + 1)?;
            if c.use_my_metrics {
                phantoms = theirs;
            }
            self.place(&c, m, base, start)?;
        }
        self.m.moves.truncate(own);
        Ok(phantoms)
    }

    /// Moves the component loaded from `start` into place, its offset moved by `m`. Anchors count
    /// the composite's points from `base`.
    fn place(
        &mut self,
        c: &Component,
        m: (f32, f32),
        base: usize,
        start: usize,
    ) -> Result<(), OutlineError> {
        let [xx, yx, xy, yy] = c.matrix;
        let matrix = Affine::new([xx, yx, xy, yy, 0.0, 0.0]);
        if !matrix.moves_only {
            for p in &mut self.m.points[start..] {
                (p.0, p.1) = matrix.place(p.0, p.1);
            }
        }
        let (dx, dy) = match c.placement {
            Placement::Offset(dx, dy) if c.scaled_offset => matrix.place(dx + m.0, dy + m.1),
            Placement::Offset(dx, dy) => (dx + m.0, dy + m.1),
            Placement::Anchor(ours, theirs) => {
                let ours = self.m.points[base..start]
                    .get(usize::from(ours))
                    .ok_or(OutlineError::Malformed)?;
                let theirs = self.m.points[start..]
                    .get(usize::from(theirs))
                    .ok_or(OutlineError::Malformed)?;
                (ours.0 - theirs.0, ours.1 - theirs.1)
            }
        };
        for p in &mut self.m.points[start..] {
            p.0 += dx;
            p.1 += dy;
        }
        Ok(())
    }

    /// `glyph`'s phantom points from its bounds and metrics, before deltas.
    fn phantoms(&self, glyph: u16) -> Result<Phantoms, OutlineError> {
        let bounds = self
            .glyf
            .bounds(glyph)
            .map_err(|_| OutlineError::Malformed)?;
        let (bearing, advance) = self
            .hmtx
            .map_or((None, None), |h| (h.side_bearing(glyph), h.advance(glyph)));
        let x_min = bounds.map_or(0.0, |b| f32::from(b[0]));
        let left = x_min - bearing.map_or(x_min, f32::from);
        let right = left + advance.map_or(0.0, f32::from);
        Ok([(left, 0.0), (right, 0.0), (0.0, 0.0), (0.0, 0.0)])
    }

    /// Fills the middle third of `work` with the gvar deltas for the points in the first third.
    /// `contours` is where this glyph's ends start in `ends`, None when it has no contours.
    fn vary(&mut self, glyph: u16, contours: Option<usize>) -> Result<(), OutlineError> {
        let m = &mut *self.m;
        let n = m.work.len();
        m.work.resize(n * 3, (0.0, 0.0));
        m.work[n..n * 2].fill((0.0, 0.0));
        m.touched.resize(n, false);
        let (original, rest) = m.work.split_at_mut(n);
        let (deltas, tuple) = rest.split_at_mut(n);
        let shape = Shape {
            points: original,
            ends: contours.map_or(&[], |first| &m.ends[first..]),
        };
        let mut scratch = Scratch {
            deltas: tuple,
            touched: &mut m.touched,
        };
        self.gvar
            .deltas(glyph, self.coords, shape, deltas, &mut scratch)
            .ok_or(OutlineError::Malformed)?;
        Ok(())
    }

    /// The phantom points, the last four of the `count + 4` in `work`, moved by their deltas.
    fn varied_phantoms(&self, count: usize) -> Phantoms {
        let n = count + 4;
        let mut out = [(0.0, 0.0); 4];
        for (i, o) in out.iter_mut().enumerate() {
            let (p, d) = (self.m.work[count + i], self.m.work[n + count + i]);
            *o = (p.0 + d.0, p.1 + d.1);
        }
        out
    }
}
