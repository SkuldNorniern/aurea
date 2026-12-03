//! A path's coverage as bytes, from a white fill.

use crate::cpu::raster::item;
use alloc::sync::Arc;
use alloc::vec;
use aurea_foundation::AureaResult;
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::point::Point;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::color::Color;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::fill::PathScratch;
use core::mem;

/// Draws `path` white into `buf`, leaving each pixel's alpha in its top byte.
pub(crate) fn draw_alpha(
    path: &Path,
    paint: &Paint,
    origin: Point,
    (width, height): (u32, u32),
    buf: &mut [u32],
    scratch: &mut PathScratch,
) -> AureaResult<()> {
    let shift = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
    // The shifted commands reuse the buffer from the last call, so only the first one allocates.
    let mut moved = Path {
        commands: mem::take(&mut scratch.shifted),
        fill_rule: path.fill_rule,
    };
    moved.commands.clear();
    moved.commands.reserve(path.commands.len());
    for command in &path.commands {
        moved.commands.push(match *command {
            PathCommand::MoveTo(p) => PathCommand::MoveTo(shift(p)),
            PathCommand::LineTo(p) => PathCommand::LineTo(shift(p)),
            PathCommand::QuadTo(c, p) => PathCommand::QuadTo(shift(c), shift(p)),
            PathCommand::CubicTo(a, b, p) => PathCommand::CubicTo(shift(a), shift(b), shift(p)),
            PathCommand::Close => PathCommand::Close,
        });
    }
    let white = Paint {
        color: Color::rgb(255, 255, 255),
        ..paint.clone()
    };
    let drawn = item::draw_path(
        &moved,
        &white,
        BlendMode::Normal,
        &mut Band::whole(&mut *buf),
        scratch,
        width,
        ClipBox::surface(width, height),
    );
    scratch.shifted = moved.commands;
    drawn
}

/// The path's coverage over `width` by `height` pixels from `origin`, one byte a pixel: the
/// alpha of its white fill.
pub(crate) fn of_path(
    path: &Path,
    paint: &Paint,
    origin: Point,
    size: (u32, u32),
) -> AureaResult<Arc<[u8]>> {
    let mut buf = vec![0u32; size.0 as usize * size.1 as usize];
    draw_alpha(
        path,
        paint,
        origin,
        size,
        &mut buf,
        &mut PathScratch::default(),
    )?;
    Ok(buf.iter().map(|px| px.to_be_bytes()[0]).collect())
}

#[cfg(test)]
mod tests {

    use aurea_raster::geometry::path::Path;
    use aurea_raster::geometry::path::PathCommand;
    use aurea_raster::geometry::point::Point;
    use aurea_raster::paint::Paint;

    #[test]
    fn a_paths_coverage_is_one_byte_a_pixel() {
        let mut path = Path::new();
        for (i, (x, y)) in [(1.5, 1.0), (6.0, 1.0), (3.0, 5.25)]
            .into_iter()
            .enumerate()
        {
            let p = Point::new(x, y);
            path.commands.push(if i == 0 {
                PathCommand::MoveTo(p)
            } else {
                PathCommand::LineTo(p)
            });
        }
        path.commands.push(PathCommand::Close);
        let (origin, size) = (Point::new(0.0, 0.0), (8, 6));
        let got = super::of_path(&path, &Paint::new(), origin, size).unwrap();
        assert_eq!(got.len(), 8 * 6, "one byte a pixel");
        assert_eq!(got[2 * 8 + 3], 255, "inside");
        assert_eq!(got[5 * 8 + 7], 0, "outside");
    }
}
