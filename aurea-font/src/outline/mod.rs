//! Glyph outlines, drawn unhinted into a [`Pen`].

use aurea_math::round;

use crate::font::Font;
use crate::table::cff::{self, Cff};
use crate::table::glyf::{Component, Glyf, Glyph, Placement, Point, Simple};
#[cfg(feature = "alloc")]
use crate::table::gvar::Gvar;
use crate::table::hmtx::Hmtx;

#[cfg(feature = "alloc")]
mod varied;

#[cfg(feature = "alloc")]
pub use varied::Memory;

/// Receives an outline, y up from the baseline.
pub trait Pen {
    /// Starts a contour at a point.
    fn move_to(&mut self, x: f32, y: f32);
    /// A straight line to a point.
    fn line_to(&mut self, x: f32, y: f32);
    /// A quadratic curve through control `c` to a point.
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32);
    /// A cubic curve through controls `c0` and `c1` to a point.
    fn cubic_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32);
    /// Ends the contour back at its start.
    fn close(&mut self);
}

/// Why a glyph has no outline to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutlineError {
    /// The face has no outlines this crate reads.
    NoOutlines,
    /// The glyph id is past the face's last glyph.
    NoGlyph,
    /// The glyph's data can't be read, or its components nest too deep.
    Malformed,
}

/// How deep components may nest. Real fonts use 2 or 3.
const MAX_DEPTH: u8 = 16;

/// A 2x3 affine transform in design units: x' = a·x + c·y + e, y' = b·x + d·y + f.
#[derive(Clone, Copy, Debug)]
struct Affine {
    m: [f32; 6],
    /// Only moves, no matrix.
    moves_only: bool,
}

impl Affine {
    fn new(m: [f32; 6]) -> Self {
        Self {
            m,
            moves_only: [m[0], m[1], m[2], m[3]] == [1.0, 0.0, 0.0, 1.0],
        }
    }

    /// Places a point. With a matrix the result rounds to whole design units like FreeType, so
    /// components meet exactly.
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.m;
        if self.moves_only {
            return (x + e, y + f);
        }
        // each product rounds on its own, like FreeType's fixed point multiply
        (
            round(a * x) + round(c * y) + e,
            round(b * x) + round(d * y) + f,
        )
    }
}

/// The placements from a component out to the glyph drawn, innermost first.
#[derive(Clone, Copy, Debug)]
struct Chain<'p> {
    local: Affine,
    outer: Option<&'p Chain<'p>>,
}

impl Chain<'_> {
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = self.local.place(x, y);
        match self.outer {
            Some(outer) => outer.place(x, y),
            None => (x, y),
        }
    }
}

/// A face's outlines with the tables they need found once, for drawing many glyphs.
///
/// Get it once with [`Font::outlines`] and keep it, it only borrows the font bytes.
///
/// ```
/// use aurea_font::{Font, Memory, Pen};
///
/// fn draw_line(font: &Font, glyphs: &[u16], coords: &[i16], pen: &mut impl Pen) {
///     let Some(outlines) = font.outlines() else { return };
///     // one Memory for the whole line, it grows to the biggest glyph and stays
///     let mut memory = Memory::default();
///     for &glyph in glyphs {
///         let _ = outlines.draw_with(glyph, 13.0, coords, &mut memory, pen);
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Outlines<'a> {
    kind: Kind<'a>,
    units_per_em: u16,
    /// The deltas that vary TrueType outlines.
    #[cfg(feature = "alloc")]
    gvar: Option<Gvar<'a>>,
}

#[derive(Clone, Copy, Debug)]
enum Kind<'a> {
    /// TrueType, with the metrics that place a glyph's origin.
    Glyf(Glyf<'a>, Option<Hmtx<'a>>),
    /// PostScript, whose charstrings start at the origin.
    Cff(Cff<'a>),
}

impl<'a> Font<'a> {
    /// The face's outlines, when it has outlines this crate reads.
    pub fn outlines(&self) -> Option<Outlines<'a>> {
        let kind = match self.glyf() {
            Some(glyf) => Kind::Glyf(glyf, self.hmtx()),
            None => Kind::Cff(self.cff()?),
        };
        Some(Outlines {
            kind,
            units_per_em: self.head()?.units_per_em(),
            #[cfg(feature = "alloc")]
            gvar: self.gvar(),
        })
    }

    /// Draws `glyph` at `size` pixels per em into `pen`, unhinted; see [`Outlines::draw`].
    ///
    /// ```
    /// use aurea_font::{Font, Pen};
    ///
    /// #[derive(Default)]
    /// struct Contours(usize);
    /// impl Pen for Contours {
    ///     fn move_to(&mut self, _: f32, _: f32) { self.0 += 1 }
    ///     fn line_to(&mut self, _: f32, _: f32) {}
    ///     fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
    ///     fn cubic_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
    ///     fn close(&mut self) {}
    /// }
    ///
    /// fn contours(font: &Font, glyph: u16) -> usize {
    ///     let mut pen = Contours::default();
    ///     font.draw(glyph, 16.0, &mut pen).map_or(0, |()| pen.0)
    /// }
    /// ```
    pub fn draw(&self, glyph: u16, size: f32, pen: &mut impl Pen) -> Result<(), OutlineError> {
        self.outlines()
            .ok_or(OutlineError::NoOutlines)?
            .draw(glyph, size, pen)
    }
}

impl Outlines<'_> {
    /// Draws `glyph` at `size` pixels per em into `pen`, unhinted. A glyph with no outline, such
    /// as a space, draws nothing and is `Ok`.
    pub fn draw(&self, glyph: u16, size: f32, pen: &mut impl Pen) -> Result<(), OutlineError> {
        self.draw_at(glyph, size, &[], pen)
    }

    /// Draws `glyph` like [`Outlines::draw`], at `coords` on a variable font's axes.
    ///
    /// `coords` has one value per axis, in [`Fvar::axes`](crate::table::fvar::Fvar::axes) order.
    /// Each is normalized: -1 at the axis min, 0 at its default, 1 at its max, in F2Dot14 bits
    /// (`16384` is 1). If the font has `avar`, map them through it first. A shaper such as
    /// harfrust gives coords already like this. Missing axes and an empty slice mean the default.
    ///
    /// TrueType outlines vary with the `alloc` feature, without it they draw at the default. CFF2
    /// isn't read yet. This allocates on each call, use `Outlines::draw_with` for many glyphs.
    ///
    /// ```
    /// use aurea_font::{Font, Pen};
    ///
    /// fn draw_bold(font: &Font, glyph: u16, pen: &mut impl Pen) {
    ///     let (Some(outlines), Some(fvar)) = (font.outlines(), font.fvar()) else { return };
    ///     // wght at its max, the other axes at their defaults
    ///     let coords: Vec<i16> = fvar
    ///         .axes()
    ///         .map(|a| if a.tag == *b"wght" { 16384 } else { 0 })
    ///         .collect();
    ///     let _ = outlines.draw_at(glyph, 13.0, &coords, pen);
    /// }
    /// ```
    pub fn draw_at(
        &self,
        glyph: u16,
        size: f32,
        coords: &[i16],
        pen: &mut impl Pen,
    ) -> Result<(), OutlineError> {
        #[cfg(feature = "alloc")]
        return self.draw_with(glyph, size, coords, &mut Memory::default(), pen);
        #[cfg(not(feature = "alloc"))]
        {
            let _ = coords;
            self.draw_default(glyph, size, pen)
        }
    }

    /// Draws like [`Outlines::draw_at`], with `memory` as its buffers. Keep one [`Memory`] and
    /// pass it to every draw, then varied glyphs stop allocating once it has grown. See
    /// [`Outlines`] for an example.
    #[cfg(feature = "alloc")]
    pub fn draw_with(
        &self,
        glyph: u16,
        size: f32,
        coords: &[i16],
        memory: &mut Memory,
        pen: &mut impl Pen,
    ) -> Result<(), OutlineError> {
        if let (Kind::Glyf(glyf, hmtx), Some(gvar)) = (self.kind, self.gvar)
            && coords.iter().any(|&c| c != 0)
        {
            if glyph >= glyf.glyph_count() {
                return Err(OutlineError::NoGlyph);
            }
            let scale = self.scale(size);
            return varied::draw((glyf, hmtx, gvar), coords, glyph, scale, memory, pen);
        }
        self.draw_default(glyph, size, pen)
    }

    fn scale(&self, size: f32) -> f32 {
        if self.units_per_em == 0 {
            0.0
        } else {
            size / f32::from(self.units_per_em)
        }
    }

    fn draw_default(&self, glyph: u16, size: f32, pen: &mut impl Pen) -> Result<(), OutlineError> {
        let scale = self.scale(size);
        let (glyf, hmtx) = match &self.kind {
            Kind::Glyf(glyf, hmtx) => (glyf, hmtx),
            Kind::Cff(cff) => return cff::draw(cff, glyph, size, self.units_per_em, pen),
        };
        if glyph >= glyf.glyph_count() {
            return Err(OutlineError::NoGlyph);
        }
        let shift = match hmtx {
            Some(hmtx) => -phantom_x(glyf, hmtx, glyph, 0)?,
            None => 0.0,
        };
        let origin = Chain {
            local: Affine::new([1.0, 0.0, 0.0, 1.0, shift, 0.0]),
            outer: None,
        };
        draw_glyph(glyf, glyph, Some(&origin), scale, 0, pen)
    }
}

fn draw_glyph(
    glyf: &Glyf,
    glyph: u16,
    chain: Option<&Chain>,
    scale: f32,
    depth: u8,
    pen: &mut impl Pen,
) -> Result<(), OutlineError> {
    if depth > MAX_DEPTH {
        return Err(OutlineError::Malformed);
    }
    match glyf.glyph(glyph).map_err(|_| OutlineError::Malformed)? {
        None => Ok(()),
        Some(Glyph::Simple(simple)) => draw_simple(&simple, chain, scale, pen),
        Some(Glyph::Composite(components)) => {
            for (i, component) in components.enumerate() {
                let local = placement(glyf, glyph, i, &component, depth)?;
                let inner = Chain {
                    local,
                    outer: chain,
                };
                draw_glyph(glyf, component.glyph, Some(&inner), scale, depth + 1, pen)?;
            }
            Ok(())
        }
    }
}

/// Where component `index` of `parent` goes: its matrix and offset. An anchor may name only a
/// point of the components before it.
fn placement(
    glyf: &Glyf,
    parent: u16,
    index: usize,
    component: &Component,
    depth: u8,
) -> Result<Affine, OutlineError> {
    let [xx, yx, xy, yy] = component.matrix;
    let matrix = Affine::new([xx, yx, xy, yy, 0.0, 0.0]);
    let (dx, dy) = match component.placement {
        Placement::Offset(dx, dy) if component.scaled_offset => matrix.place(dx, dy),
        Placement::Offset(dx, dy) => (dx, dy),
        Placement::Anchor(ours, theirs) => {
            let (px, py) = point(glyf, parent, usize::from(ours), Some(index), depth)?;
            let (cx, cy) = point(glyf, component.glyph, usize::from(theirs), None, depth + 1)?;
            let (cx, cy) = matrix.place(cx, cy);
            (px - cx, py - cy)
        }
    };
    Ok(Affine::new([xx, yx, xy, yy, dx, dy]))
}

/// Where `glyph`'s origin is in its own design units: its x min less its side bearing, the left
/// phantom point. A composite with a `use_my_metrics` component takes that component's, before
/// the component is placed.
fn phantom_x(glyf: &Glyf, hmtx: &Hmtx, glyph: u16, depth: u8) -> Result<f32, OutlineError> {
    if depth > MAX_DEPTH {
        return Err(OutlineError::Malformed);
    }
    if let Ok(Some(Glyph::Composite(components))) = glyf.glyph(glyph) {
        for component in components {
            if component.use_my_metrics {
                return phantom_x(glyf, hmtx, component.glyph, depth + 1);
            }
        }
    }
    let x_min = glyf.bounds(glyph).map_err(|_| OutlineError::Malformed)?;
    Ok(match (x_min, hmtx.side_bearing(glyph)) {
        (Some([x_min, ..]), Some(bearing)) => f32::from(x_min) - f32::from(bearing),
        _ => 0.0,
    })
}

/// How many points `glyph` has, components included.
fn point_count(glyf: &Glyf, glyph: u16, depth: u8) -> Result<usize, OutlineError> {
    if depth > MAX_DEPTH {
        return Err(OutlineError::Malformed);
    }
    match glyf.glyph(glyph).map_err(|_| OutlineError::Malformed)? {
        None => Ok(0),
        Some(Glyph::Simple(simple)) => Ok(simple.point_count()),
        Some(Glyph::Composite(components)) => components
            .map(|c| point_count(glyf, c.glyph, depth + 1))
            .sum(),
    }
}

/// Point `n` of `glyph` in its own design units, looking only at components before `until`.
fn point(
    glyf: &Glyf,
    glyph: u16,
    n: usize,
    until: Option<usize>,
    depth: u8,
) -> Result<(f32, f32), OutlineError> {
    if depth > MAX_DEPTH {
        return Err(OutlineError::Malformed);
    }
    match glyf.glyph(glyph).map_err(|_| OutlineError::Malformed)? {
        None => Err(OutlineError::Malformed),
        Some(Glyph::Simple(simple)) => simple
            .points()
            .nth(n)
            .map(|p| (to_f32(p.x), to_f32(p.y)))
            .ok_or(OutlineError::Malformed),
        Some(Glyph::Composite(components)) => {
            let mut before = 0;
            for (i, component) in components.enumerate() {
                if until.is_some_and(|until| i >= until) {
                    break;
                }
                let count = point_count(glyf, component.glyph, depth + 1)?;
                if n < before + count {
                    let local = placement(glyf, glyph, i, &component, depth)?;
                    let (x, y) = point(glyf, component.glyph, n - before, None, depth + 1)?;
                    return Ok(local.place(x, y));
                }
                before += count;
            }
            Err(OutlineError::Malformed)
        }
    }
}

/// Coordinates come from 16-bit deltas, f32 holds them exactly.
fn to_f32(v: i32) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let v = v as f32;
    v
}

/// Draws a simple glyph's contours, each point placed by `chain`.
fn draw_simple(
    simple: &Simple,
    chain: Option<&Chain>,
    scale: f32,
    pen: &mut impl Pen,
) -> Result<(), OutlineError> {
    let at = |x: f32, y: f32| {
        let (x, y) = chain.map_or((x, y), |c| c.place(x, y));
        (x * scale, y * scale)
    };
    let ends = (0..simple.contour_count()).map(|c| simple.contour_end(c));
    draw_contours(
        simple.points().map(flat),
        simple.point_count(),
        ends,
        at,
        pen,
    )
}

/// A point as `(x, y, on curve)`.
type Flat = (f32, f32, bool);

fn flat(p: Point) -> Flat {
    (to_f32(p.x), to_f32(p.y), p.on_curve)
}

/// Draws each contour: on-curve points are passed through, and between two off-curve points the
/// curve passes their midpoint. A contour starting off-curve starts at its last point if that is
/// on-curve, else at the midpoint of its last and first.
fn draw_contours(
    mut points: impl Iterator<Item = Flat> + Clone,
    point_count: usize,
    ends: impl Iterator<Item = Option<usize>>,
    at: impl Fn(f32, f32) -> (f32, f32),
    pen: &mut impl Pen,
) -> Result<(), OutlineError> {
    let mut start = 0;
    for end in ends {
        let end = end.ok_or(OutlineError::Malformed)?;
        if end < start || end >= point_count {
            return Err(OutlineError::Malformed);
        }
        let len = end - start + 1;
        let at = |p: Flat| at(p.0, p.1);
        let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        // start point, how many points to walk after it, and if the last one is left over.
        // only an off-curve start needs to look at the last point
        let mut walker = points.clone();
        let first = walker.next().ok_or(OutlineError::Malformed)?;
        let (origin, walk, last_left) = if first.2 {
            (at(first), len - 1, false)
        } else {
            let last = points.clone().nth(len - 1).ok_or(OutlineError::Malformed)?;
            walker = points.clone();
            if last.2 {
                (at(last), len - 1, true)
            } else {
                (mid(at(last), at(first)), len, false)
            }
        };
        pen.move_to(origin.0, origin.1);
        let mut control: Option<(f32, f32)> = None;
        let mut walked = 0;
        for p in walker.by_ref().take(walk) {
            walked += 1;
            let q = at(p);
            match (p.2, control) {
                (true, Some(c)) => {
                    pen.quad_to(c.0, c.1, q.0, q.1);
                    control = None;
                }
                (true, None) => pen.line_to(q.0, q.1),
                (false, Some(c)) => {
                    let m = mid(c, q);
                    pen.quad_to(c.0, c.1, m.0, m.1);
                    control = Some(q);
                }
                (false, None) => control = Some(q),
            }
        }
        // a pending off-curve point curves back to the start, else close draws the line back
        if let Some(c) = control {
            pen.quad_to(c.0, c.1, origin.0, origin.1);
        }
        pen.close();
        if walked < walk || (last_left && walker.next().is_none()) {
            return Err(OutlineError::Malformed);
        }
        points = walker;
        start = end + 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{OutlineError, Pen};
    use crate::{Font, samples};
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};
    use skrifa::raw::types::F2Dot14;
    use skrifa::{FontRef, GlyphId, MetadataProvider};
    use std::format;
    use std::string::String;
    use std::vec::Vec;

    /// Every command a pen got, with its points flattened.
    #[derive(Default)]
    struct Record(Vec<(u8, [f32; 6])>);

    impl Pen for Record {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push((0, [x, y, 0.0, 0.0, 0.0, 0.0]));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push((1, [x, y, 0.0, 0.0, 0.0, 0.0]));
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            self.0.push((2, [cx, cy, x, y, 0.0, 0.0]));
        }
        fn cubic_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
            self.0.push((3, [a, b, c, d, x, y]));
        }
        fn close(&mut self) {
            self.0.push((4, [0.0; 6]));
        }
    }

    impl OutlinePen for Record {
        fn move_to(&mut self, x: f32, y: f32) {
            Pen::move_to(self, x, y);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            Pen::line_to(self, x, y);
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            Pen::quad_to(self, cx, cy, x, y);
        }
        fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
            Pen::cubic_to(self, a, b, c, d, x, y);
        }
        fn close(&mut self) {
            Pen::close(self);
        }
    }

    /// Where our outline of `glyph` parts from skrifa's beyond `tolerance`, if it does.
    fn diff(
        ours: &Font,
        theirs: &FontRef,
        glyph: u16,
        (size, coords): (Option<f32>, &[i16]),
        tolerance: f32,
        skip_short: bool,
    ) -> Option<String> {
        let mut a = Record::default();
        let units = f32::from(ours.head().expect("head").units_per_em());
        let drawn = ours.outlines().expect("outlines").draw_at(
            glyph,
            size.unwrap_or(units),
            coords,
            &mut a,
        );
        let mut b = Record::default();
        let location: Vec<F2Dot14> = coords.iter().map(|&c| F2Dot14::from_bits(c)).collect();
        let settings = DrawSettings::unhinted(
            size.map_or(Size::unscaled(), Size::new),
            LocationRef::new(&location),
        );
        let theirs = theirs
            .outline_glyphs()
            .get(GlyphId::new(u32::from(glyph)))
            .map(|o| o.draw(settings, &mut b));
        if !matches!(theirs, Some(Ok(_))) {
            return (drawn.is_ok() && !a.0.is_empty())
                .then(|| format!("skrifa draws nothing, ours {:?}", a.0));
        }
        if let Err(e) = drawn {
            return Some(format!("ours failed: {e:?}"));
        }
        // with `skip_short`, a line of at most 1/8 px on one side only counts as one the other
        // side dropped: skrifa cuts CFF points to whole units and 1/64 px first, and a line that
        // shrinks to nothing there is gone. ours keeps it
        let limit = if skip_short && size.is_some() {
            1.0 / 8.0
        } else {
            -1.0
        };
        // in design units skrifa floors every CFF point to a whole unit, then drops what that
        // makes empty (fontTools agrees with ours); ours goes through the same steps to compare
        let a = if skip_short && size.is_none() {
            Record(floored(&a.0))
        } else {
            a
        };
        aligned(&a.0, &b.0, tolerance, limit)
    }

    /// Where `a` and `b` part, walking both and skipping on one side what rounding drops on the
    /// other: lines and contours within `limit`.
    fn aligned(
        a: &[(u8, [f32; 6])],
        b: &[(u8, [f32; 6])],
        tolerance: f32,
        limit: f32,
    ) -> Option<String> {
        let same = |(ka, pa): &(u8, [f32; 6]), (kb, pb): &(u8, [f32; 6])| {
            ka == kb && pa.iter().zip(pb).all(|(x, y)| (x - y).abs() <= tolerance)
        };
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if same(&a[i], &b[j]) {
                (i, j) = (i + 1, j + 1);
            } else if short_line(a, i, limit) {
                i += 1;
            } else if short_line(b, j, limit) {
                j += 1;
            } else if let Some(past) = tiny_contour(a, i, limit) {
                i = past;
            } else if let Some(past) = tiny_contour(b, j, limit) {
                j = past;
            } else {
                return Some(format!(
                    "command {i}/{j}: ours {:?}, skrifa {:?}",
                    a[i], b[j]
                ));
            }
        }
        let rest_a = (i..a.len()).all(|k| short_line(a, k, limit));
        let rest_b = (j..b.len()).all(|k| short_line(b, k, limit));
        (!(rest_a && rest_b)).then(|| {
            format!(
                "ours {} commands, skrifa {}: ours tail {:?}, skrifa tail {:?}",
                a.len(),
                b.len(),
                a.get(i..),
                b.get(j..)
            )
        })
    }

    /// `commands` floored to whole units, then without lines that don't move, a last line onto
    /// the contour's start, or contours that draw nothing: what skrifa gives for CFF.
    fn floored(commands: &[(u8, [f32; 6])]) -> Vec<(u8, [f32; 6])> {
        let mut out: Vec<(u8, [f32; 6])> = Vec::with_capacity(commands.len());
        let (mut at, mut start, mut contour) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32), 0);
        for &(kind, p) in commands {
            let p = p.map(f32::floor);
            match kind {
                0 => {
                    (at, start, contour) = ((p[0], p[1]), (p[0], p[1]), out.len());
                    out.push((kind, p));
                }
                1 => {
                    if (p[0], p[1]) != at {
                        out.push((kind, p));
                        at = (p[0], p[1]);
                    }
                }
                4 => {
                    if matches!(out.last(), Some((1, l)) if (l[0], l[1]) == start) {
                        out.pop();
                    }
                    if out.len() == contour + 1 {
                        out.truncate(contour);
                    } else {
                        out.push((kind, p));
                    }
                }
                _ => {
                    at = if kind == 2 {
                        (p[2], p[3])
                    } else {
                        (p[4], p[5])
                    };
                    out.push((kind, p));
                }
            }
        }
        out
    }

    /// When command `i` starts a contour that stays within `limit` of its start, where the
    /// commands after it begin: such a contour rounds to nothing on a 1/64 px grid.
    fn tiny_contour(commands: &[(u8, [f32; 6])], i: usize, limit: f32) -> Option<usize> {
        let (0, start) = *commands.get(i)? else {
            return None;
        };
        let near = |x: f32, y: f32| (x - start[0]).abs() <= limit && (y - start[1]).abs() <= limit;
        for (k, (kind, p)) in commands.iter().enumerate().skip(i + 1) {
            let inside = match kind {
                1 => near(p[0], p[1]),
                2 => near(p[0], p[1]) && near(p[2], p[3]),
                3 => near(p[0], p[1]) && near(p[2], p[3]) && near(p[4], p[5]),
                4 => return Some(k + 1),
                _ => false,
            };
            if !inside {
                return None;
            }
        }
        None
    }

    /// Whether command `i` is a line no longer than `limit` either way.
    fn short_line(commands: &[(u8, [f32; 6])], i: usize, limit: f32) -> bool {
        let end = |(kind, p): &(u8, [f32; 6])| match kind {
            0 | 1 => Some((p[0], p[1])),
            2 => Some((p[2], p[3])),
            3 => Some((p[4], p[5])),
            _ => None,
        };
        let (Some((kind, p)), Some(before)) =
            (commands.get(i), commands[..i].iter().rev().find_map(end))
        else {
            return false;
        };
        let near = |to: (f32, f32)| (p[0] - to.0).abs() <= limit && (p[1] - to.1).abs() <= limit;
        // a last line that ends where the contour began is the close's own
        let start = commands[..i]
            .iter()
            .rev()
            .find(|(k, _)| *k == 0)
            .map(|(_, m)| (m[0], m[1]));
        let closing = matches!(commands.get(i + 1), Some((4, _))) && start.is_some_and(near);
        *kind == 1 && (near(before) || closing)
    }

    #[test]
    fn truetype_outlines_match_skrifa() {
        let mut checked = 0;
        samples::each_face(|name, bytes, index| {
            let ours = Font::from_index(bytes, index).expect("face");
            if ours.glyf().is_none() {
                return;
            }
            let theirs = FontRef::from_index(bytes, index).expect("face");
            for glyph in 0..ours.maxp().expect("maxp").glyph_count() {
                if let Some(d) = diff(&ours, &theirs, glyph, (None, &[]), 1e-3, false) {
                    panic!("{name} {index} glyph {glyph}: {d}");
                }
                // skrifa snaps scaled points to 1/64 px before midpoints; ours stay exact.
                if let Some(d) = diff(&ours, &theirs, glyph, (Some(13.0), &[]), 1.0 / 32.0, false) {
                    panic!("{name} {index} glyph {glyph} at 13 px: {d}");
                }
                checked += 1;
            }
        });
        assert!(checked > 0);
    }

    /// Coordinate sets to draw at: each axis alone at its ends and halfway, then all at once
    /// somewhere uneven.
    fn places(axes: usize) -> Vec<Vec<i16>> {
        let mut out = Vec::new();
        for i in 0..axes {
            for v in [-16384, -8192, 8192, 16384] {
                let mut place = std::vec![0; axes];
                place[i] = v;
                out.push(place);
            }
        }
        out.push(
            (0..axes)
                .map(|i| if i % 2 == 0 { 6062 } else { -11141 })
                .collect(),
        );
        out
    }

    #[test]
    fn varied_truetype_outlines_match_skrifa() {
        samples::each_face(|name, bytes, index| {
            let ours = Font::from_index(bytes, index).expect("face");
            let (Some(_), Some(gvar)) = (ours.glyf(), ours.gvar()) else {
                return;
            };
            let theirs = FontRef::from_index(bytes, index).expect("face");
            for place in places(gvar.axis_count()) {
                for glyph in 0..ours.maxp().expect("maxp").glyph_count() {
                    // skrifa rounds deltas to whole units at design size, the origin's too; ours
                    // keeps them
                    if let Some(d) = diff(&ours, &theirs, glyph, (None, &place), 1.0 + 1e-3, false)
                    {
                        panic!("{name} {index} glyph {glyph} at {place:?}: {d}");
                    }
                    let at_13 = (Some(13.0), place.as_slice());
                    if let Some(d) = diff(&ours, &theirs, glyph, at_13, 1.0 / 32.0, false) {
                        panic!("{name} {index} glyph {glyph} at {place:?}, 13 px: {d}");
                    }
                }
            }
        });
    }

    #[test]
    fn cff_outlines_match_skrifa() {
        let mut checked = 0;
        samples::each_face(|name, bytes, index| {
            let ours = Font::from_index(bytes, index).expect("face");
            if ours.glyf().is_some() || ours.cff().is_none() {
                return;
            }
            let theirs = FontRef::from_index(bytes, index).expect("face");
            for glyph in 0..ours.maxp().expect("maxp").glyph_count() {
                // skrifa sums in 16.16, so a value at a whole unit can floor either side of ours
                if let Some(d) = diff(&ours, &theirs, glyph, (None, &[]), 1.0 + 1e-3, true) {
                    panic!("{name} {index} glyph {glyph}: {d}");
                }
                if let Some(d) = diff(&ours, &theirs, glyph, (Some(13.0), &[]), 1.0 / 32.0, true) {
                    panic!("{name} {index} glyph {glyph} at 13 px: {d}");
                }
                checked += 1;
            }
        });
        assert!(checked > 0, "no CFF font to check");
    }

    #[test]
    fn missing_glyphs_and_faces_without_outlines_are_errors() {
        let tuffy = Font::from_index(samples::TUFFY, 0).expect("Tuffy");
        let count = tuffy.maxp().expect("maxp").glyph_count();
        assert_eq!(
            tuffy.draw(count, 12.0, &mut Record::default()),
            Err(OutlineError::NoGlyph)
        );
    }
}
