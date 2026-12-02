//! TrueType outlines away from the default instance. Each glyph is loaded whole, its `gvar` deltas
//! added, then drawn: deltas need every point of a contour, and anchors need the varied points.

use alloc::vec::Vec;

use aurea_math::floor;

use super::{Affine, Flat, MAX_DEPTH, OutlineError, Pen, draw_contours, flat};
use crate::table::glyf::{Component, Glyf, Glyph, Placement, Simple};
use crate::table::gvar::{Gvar, Scratch, Shape};
use crate::table::hmtx::Hmtx;

/// The four phantom points: origin, advance, and the two vertical ones, which nothing here reads.
type Phantoms = [(f32, f32); 4];

/// A glyph being loaded, points in design units.
struct Loader<'a, 'c> {
    glyf: Glyf<'a>,
    hmtx: Option<Hmtx<'a>>,
    gvar: Gvar<'a>,
    coords: &'c [i16],
    points: Vec<Flat>,
    ends: Vec<usize>,
    /// One glyph's original points and deltas at a time.
    original: Vec<(f32, f32)>,
    deltas: Vec<(f32, f32)>,
    tuple: Vec<(f32, f32)>,
    touched: Vec<bool>,
    contour_ends: Vec<usize>,
}

/// Draws `glyph` at `coords` like the default instance draws it, in pixels at `scale` per unit.
pub(super) fn draw(
    glyf: Glyf,
    hmtx: Option<Hmtx>,
    gvar: Gvar,
    coords: &[i16],
    glyph: u16,
    scale: f32,
    pen: &mut impl Pen,
) -> Result<(), OutlineError> {
    let mut loader = Loader {
        glyf,
        hmtx,
        gvar,
        coords,
        points: Vec::new(),
        ends: Vec::new(),
        original: Vec::new(),
        deltas: Vec::new(),
        tuple: Vec::new(),
        touched: Vec::new(),
        contour_ends: Vec::new(),
    };
    let phantoms = loader.load(glyph, 0)?;
    let shift = if hmtx.is_some() { -phantoms[0].0 } else { 0.0 };
    let at = |x: f32, y: f32| ((x + shift) * scale, y * scale);
    let ends = loader.ends.iter().map(|&e| Some(e));
    draw_contours(
        loader.points.iter().copied(),
        loader.points.len(),
        ends,
        at,
        pen,
    )
}

impl Loader<'_, '_> {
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
                self.original.clear();
                self.original.extend_from_slice(&phantoms);
                self.vary(glyph, false)?;
                Ok(self.varied_phantoms(0))
            }
            Some(Glyph::Simple(simple)) => self.load_simple(glyph, &simple, phantoms),
            Some(Glyph::Composite(components)) => {
                let components: Vec<Component> = components.collect();
                self.load_composite(glyph, &components, phantoms, depth)
            }
        }
    }

    fn load_simple(
        &mut self,
        glyph: u16,
        simple: &Simple,
        phantoms: Phantoms,
    ) -> Result<Phantoms, OutlineError> {
        let base = self.points.len();
        self.points.extend(simple.points().map(flat));
        let count = self.points.len() - base;
        if count != simple.point_count() {
            return Err(OutlineError::Malformed);
        }
        self.contour_ends.clear();
        for c in 0..simple.contour_count() {
            let end = simple.contour_end(c).ok_or(OutlineError::Malformed)?;
            self.contour_ends.push(end);
            self.ends.push(base + end);
        }
        self.original.clear();
        self.original
            .extend(self.points[base..].iter().map(|p| (p.0, p.1)));
        self.original.extend_from_slice(&phantoms);
        self.vary(glyph, true)?;
        for (p, d) in self.points[base..].iter_mut().zip(&self.deltas) {
            p.0 += d.0;
            p.1 += d.1;
        }
        Ok(self.varied_phantoms(count))
    }

    /// A composite's points are its components' offsets, which its deltas move.
    fn load_composite(
        &mut self,
        glyph: u16,
        components: &[Component],
        mut phantoms: Phantoms,
        depth: u8,
    ) -> Result<Phantoms, OutlineError> {
        self.original.clear();
        for c in components {
            self.original.push(match c.placement {
                Placement::Offset(dx, dy) => (dx, dy),
                Placement::Anchor(..) => (0.0, 0.0),
            });
        }
        self.original.extend_from_slice(&phantoms);
        self.vary(glyph, false)?;
        // whole units like the offsets they move, halves up as in FreeType
        let up = |v: f32| floor(v + 0.5);
        let moves: Vec<(f32, f32)> = self.deltas.iter().map(|d| (up(d.0), up(d.1))).collect();
        for (p, m) in phantoms.iter_mut().zip(&moves[components.len()..]) {
            p.0 += m.0;
            p.1 += m.1;
        }
        let base = self.points.len();
        for (c, &m) in components.iter().zip(&moves) {
            let start = self.points.len();
            let theirs = self.load(c.glyph, depth + 1)?;
            if c.use_my_metrics {
                phantoms = theirs;
            }
            self.place(c, m, base, start)?;
        }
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
            for p in &mut self.points[start..] {
                (p.0, p.1) = matrix.place(p.0, p.1);
            }
        }
        let (dx, dy) = match c.placement {
            Placement::Offset(dx, dy) if c.scaled_offset => matrix.place(dx + m.0, dy + m.1),
            Placement::Offset(dx, dy) => (dx + m.0, dy + m.1),
            Placement::Anchor(ours, theirs) => {
                let ours = self.points[base..start]
                    .get(usize::from(ours))
                    .ok_or(OutlineError::Malformed)?;
                let theirs = self.points[start..]
                    .get(usize::from(theirs))
                    .ok_or(OutlineError::Malformed)?;
                (ours.0 - theirs.0, ours.1 - theirs.1)
            }
        };
        for p in &mut self.points[start..] {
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

    /// Fills `deltas` for `original`, contours inferred from `contour_ends` when `simple`.
    fn vary(&mut self, glyph: u16, simple: bool) -> Result<(), OutlineError> {
        let n = self.original.len();
        self.deltas.clear();
        self.deltas.resize(n, (0.0, 0.0));
        self.tuple.resize(n, (0.0, 0.0));
        self.touched.resize(n, false);
        let shape = Shape {
            points: &self.original,
            ends: if simple { &self.contour_ends } else { &[] },
        };
        let mut scratch = Scratch {
            deltas: &mut self.tuple,
            touched: &mut self.touched,
        };
        self.gvar
            .deltas(glyph, self.coords, shape, &mut self.deltas, &mut scratch)
            .ok_or(OutlineError::Malformed)?;
        Ok(())
    }

    /// The last four of `original` moved by their deltas, past `count` points.
    fn varied_phantoms(&self, count: usize) -> Phantoms {
        let mut out = [(0.0, 0.0); 4];
        for (i, o) in out.iter_mut().enumerate() {
            let (p, d) = (self.original[count + i], self.deltas[count + i]);
            *o = (p.0 + d.0, p.1 + d.1);
        }
        out
    }
}
