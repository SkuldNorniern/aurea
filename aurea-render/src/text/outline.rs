//! Glyph outlines as [`Path`]s, for apps that draw text as vector shapes.

use alloc::vec;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use aurea_font::Memory;
use aurea_font::{Font as OurFont, Pen};
use aurea_math::{ceil, floor};
#[cfg(feature = "std")]
use core::cell::RefCell;
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
#[cfg(feature = "std")]
use std::thread_local;

use crate::text::glyph::{FaceData, GlyphCoverage};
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
