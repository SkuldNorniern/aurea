//! Glyph outlines as [`Path`]s, for apps that draw text as vector shapes.

use alloc::vec;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use aurea_font::Memory;
use aurea_font::{Font as OurFont, Pen};
use aurea_math::{ceil, floor, sqrt};
#[cfg(feature = "std")]
use core::cell::RefCell;
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
#[cfg(feature = "std")]
use std::thread_local;

use crate::text::glyph::{FaceData, GlyphCoverage, SHEAR, Synthetic};
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::numeric::f32_to_i32_clamped;
use aurea_raster::numeric::f32_to_u32_clamped;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::color::Color;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::fill::{PathScratch, fill_path};

struct PathPen(Path);

impl Pen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.commands.push(PathCommand::MoveTo(Point::new(x, -y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.commands.push(PathCommand::LineTo(Point::new(x, -y)));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0
            .commands
            .push(PathCommand::QuadTo(Point::new(cx, -cy), Point::new(x, -y)));
    }

    fn cubic_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
        self.0.commands.push(PathCommand::CubicTo(
            Point::new(c0x, -c0y),
            Point::new(c1x, -c1y),
            Point::new(x, -y),
        ));
    }

    fn close(&mut self) {
        self.0.commands.push(PathCommand::Close);
    }
}

/// skrifa draws what aurea-font can't yet: CFF2.
impl OutlinePen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        Pen::move_to(self, x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        Pen::line_to(self, x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        Pen::quad_to(self, cx, cy, x, y);
    }

    fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
        Pen::cubic_to(self, c0x, c0y, c1x, c1y, x, y);
    }

    fn close(&mut self) {
        Pen::close(self);
    }
}

#[cfg(feature = "std")]
thread_local! {
    /// Buffers for varied outlines, kept per thread so drawing allocates once.
    static MEMORY: RefCell<Memory> = RefCell::default();
}

/// `glyph`'s outline at `size` pixels, with the pen at the origin on the baseline and y pointing
/// down. `None` for a glyph with no outline (a space, or a bitmap-only emoji). For a face from
/// [`TextRenderer::face_data`](crate::text::TextRenderer::face_data), or use
/// [`TextRenderer::glyph_outline`](crate::text::TextRenderer::glyph_outline).
///
/// ```
/// use aurea_render::text::{TextRenderer, font::Font, outline::glyph_outline};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("", 48.0);
/// let glyph = renderer.shape("O", (&font).into())?.glyphs[0];
/// let face = renderer.face_data(glyph.face)?;
/// assert!(glyph_outline(&face, glyph.id, 48.0).is_some());
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn glyph_outline(face: &FaceData, glyph: u16, size: f32) -> Option<Path> {
    let mut path = plain_outline(face, glyph, size)?;
    let synthetic = face.synthetic();
    if !synthetic.is_none() {
        synthesize(&mut path, synthetic, size);
    }
    Some(path)
}

/// Bolds and slants `path` as `synthetic` says, at `size` pixels. Bold moves each edge out by half
/// the strength, then back by the same, so the left and bottom edges stay where they were and the
/// glyph grows right and up; the advance grows by the strength.
pub(crate) fn synthesize(path: &mut Path, synthetic: Synthetic, size: f32) {
    let strength = synthetic.strength(size);
    if strength > 0.0 {
        embolden(path, strength / 2.0);
    }
    if synthetic.oblique {
        each_point(path, |p| p.x -= p.y * SHEAR);
    }
}

fn embolden(path: &mut Path, grow: f32) {
    let mut points: Vec<Point> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    for command in &path.commands {
        match command {
            PathCommand::MoveTo(p) => {
                starts.push(points.len());
                points.push(*p);
            }
            PathCommand::LineTo(p) => points.push(*p),
            PathCommand::QuadTo(a, b) => points.extend([*a, *b]),
            PathCommand::CubicTo(a, b, c) => points.extend([*a, *b, *c]),
            PathCommand::Close => {}
        }
    }
    starts.push(points.len());
    let contours = || starts.windows(2).map(|w| &points[w[0]..w[1]]);
    // the biggest contour is an outside one; the side away from the ink is the same for all
    let outer = contours().map(area).fold(
        0.0f32,
        |best, a| if a.abs() > best.abs() { a } else { best },
    );
    let side = if outer < 0.0 { -1.0 } else { 1.0 };
    let mut moved = Vec::with_capacity(points.len());
    for contour in contours() {
        offsets(contour, side * grow, &mut moved);
    }
    let mut at = 0;
    each_point(path, |p| {
        let o = moved[at];
        at += 1;
        *p = Point::new(p.x + o.x + grow, p.y + o.y - grow);
    });
}

/// Twice the signed area of `contour`.
fn area(contour: &[Point]) -> f32 {
    let mut sum = 0.0;
    for (i, a) in contour.iter().enumerate() {
        let b = contour[(i + 1) % contour.len()];
        sum += a.x * b.y - b.x * a.y;
    }
    sum
}

/// Pushes how far each point of `contour` moves for its edges to move `distance` to their right
/// (travelling, in the plane's own axes), mitred and capped at twice `distance`.
fn offsets(contour: &[Point], distance: f32, out: &mut Vec<Point>) {
    const NEAR: f32 = 1e-6;
    let n = contour.len();
    let unit = |from: Point, to: Point| {
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let len = sqrt(dx * dx + dy * dy);
        (len > NEAR).then(|| (dx / len, dy / len))
    };
    for i in 0..n {
        let p = contour[i];
        let before = (1..n).find_map(|k| unit(contour[(i + n - k) % n], p));
        let after = (1..n).find_map(|k| unit(p, contour[(i + k) % n]));
        let (Some(a), Some(b)) = (before, after) else {
            out.push(Point::new(0.0, 0.0));
            continue;
        };
        // the right of a direction (x, y) is (y, -x)
        let (mx, my) = (a.1 + b.1, -(a.0 + b.0));
        let mitre = (1.0 + a.0 * b.0 + a.1 * b.1).max(0.5);
        out.push(Point::new(mx / mitre * distance, my / mitre * distance));
    }
}

fn plain_outline(face: &FaceData, glyph: u16, size: f32) -> Option<Path> {
    let mut pen = PathPen(Path::new());
    if let Ok(ours) = OurFont::from_index(face.bytes(), face.index())
        && let Some(outlines) = ours.outlines()
    {
        let mut stack = [0i16; 16];
        let heap: Vec<i16>;
        let coords = if face.coords().len() <= stack.len() {
            for (to, from) in stack.iter_mut().zip(face.coords()) {
                *to = from.to_bits();
            }
            &stack[..face.coords().len()]
        } else {
            heap = face.coords().iter().map(|c| c.to_bits()).collect();
            &heap
        };
        #[cfg(feature = "std")]
        MEMORY
            .with_borrow_mut(|memory| outlines.draw_with(glyph, size, coords, memory, &mut pen))
            .ok()?;
        #[cfg(not(feature = "std"))]
        outlines.draw_at(glyph, size, coords, &mut pen).ok()?;
        return (!pen.0.commands.is_empty()).then_some(pen.0);
    }
    let font = FontRef::from_index(face.bytes(), face.index()).ok()?;
    let outline = font.outline_glyphs().get(GlyphId::new(u32::from(glyph)))?;
    outline
        .draw(
            DrawSettings::unhinted(Size::new(size), face.coords()),
            &mut pen,
        )
        .ok()?;
    (!pen.0.commands.is_empty()).then_some(pen.0)
}

fn each_point(path: &mut Path, mut f: impl FnMut(&mut Point)) {
    for c in &mut path.commands {
        match c {
            PathCommand::MoveTo(p) | PathCommand::LineTo(p) => f(p),
            PathCommand::QuadTo(a, b) => {
                f(a);
                f(b);
            }
            PathCommand::CubicTo(a, b, d) => {
                f(a);
                f(b);
                f(d);
            }
            PathCommand::Close => {}
        }
    }
}

pub(crate) fn outline_coverage(
    face: &FaceData,
    glyph: u16,
    size: f32,
    x_scale: f32,
) -> GlyphCoverage {
    let Some(mut path) = glyph_outline(face, glyph, size) else {
        return GlyphCoverage::default();
    };
    let (mut lo, mut hi) = (
        Point::new(f32::MAX, f32::MAX),
        Point::new(f32::MIN, f32::MIN),
    );
    each_point(&mut path, |p| {
        p.x *= x_scale;
        lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
    });
    let (left, top) = (floor(lo.x), floor(lo.y));
    each_point(&mut path, |p| *p = Point::new(p.x - left, p.y - top));
    let width = f32_to_u32_clamped(ceil(hi.x) - left).max(1);
    let height = f32_to_u32_clamped(ceil(hi.y) - top).max(1);
    let mut buf = vec![0u32; (width * height) as usize];
    fill_path(
        &path,
        Color::rgb(255, 255, 255),
        BlendMode::Normal,
        &mut Band::whole(&mut buf),
        width,
        ClipBox::surface(width, height),
        &mut PathScratch::default(),
    );
    GlyphCoverage {
        width,
        height,
        left: f32_to_i32_clamped(left),
        top: f32_to_i32_clamped(top),
        coverage: buf.iter().map(|p| p.to_be_bytes()[0]).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;

    fn letter(synthetic: Synthetic) -> (Path, GlyphCoverage) {
        let bytes = Arc::new(include_bytes!("../../fonts/Tuffy.ttf").to_vec());
        let face = FaceData::new(bytes, 0, &[])
            .expect("Tuffy")
            .with_synthetic(synthetic);
        let glyph = face.glyph_index('l');
        (
            glyph_outline(&face, glyph, 48.0).expect("outline"),
            outline_coverage(&face, glyph, 48.0, 1.0),
        )
    }

    fn bounds(path: &Path) -> (Point, Point) {
        let (mut lo, mut hi) = (
            Point::new(f32::MAX, f32::MAX),
            Point::new(f32::MIN, f32::MIN),
        );
        let mut path = path.clone();
        each_point(&mut path, |p| {
            lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
        });
        (lo, hi)
    }

    #[test]
    fn a_made_bold_outline_has_more_ink_and_keeps_its_left_and_bottom() {
        let (plain, plain_ink) = letter(Synthetic::NONE);
        let (bold, bold_ink) = letter(Synthetic::new(true, false));
        let ink = |c: &GlyphCoverage| c.coverage.iter().map(|&v| u32::from(v)).sum::<u32>();
        assert!(ink(&bold_ink) > ink(&plain_ink) * 11 / 10);
        let ((plo, phi), (blo, bhi)) = (bounds(&plain), bounds(&bold));
        let strength = Synthetic::new(true, false).strength(48.0);
        assert!((blo.x - plo.x).abs() < 0.01 && (bhi.y - phi.y).abs() < 0.01);
        assert!((bhi.x - phi.x - strength).abs() < 0.05, "{phi:?} {bhi:?}");
        assert!((plo.y - blo.y - strength).abs() < 0.05, "{plo:?} {blo:?}");
    }

    #[test]
    fn an_oblique_outline_moves_each_point_right_by_its_height() {
        let points = |path: &Path| {
            let mut path = path.clone();
            let mut all = Vec::new();
            each_point(&mut path, |p| all.push(*p));
            all
        };
        let (plain, _) = letter(Synthetic::NONE);
        let (slanted, _) = letter(Synthetic::new(false, true));
        let (plain, slanted) = (points(&plain), points(&slanted));
        assert_eq!(plain.len(), slanted.len());
        for (a, b) in plain.iter().zip(&slanted) {
            assert_eq!(a.y, b.y);
            assert!((b.x - a.x + a.y * SHEAR).abs() < 1e-3);
        }
        assert!(
            plain.iter().any(|p| p.y < -10.0),
            "something stands above the baseline"
        );
    }
}
