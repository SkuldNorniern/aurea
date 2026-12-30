//! One display item: the command to the shape that draws it.

use crate::cpu::raster::effect;
use crate::cpu::raster::image::ImageScratch;
use crate::scene::command::DrawCommand;
use crate::scene::command::quad_bounds;
use crate::scene::display_list::DisplayItem;
use aurea_foundation::AureaResult;
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::image::Sampling;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::circle;
use aurea_raster::raster::columns;
use aurea_raster::raster::fill::{self, PathScratch};
use aurea_raster::raster::glyph;
use aurea_raster::raster::gradient::{self, Over};
use aurea_raster::raster::image;
use aurea_raster::raster::pixel;
use aurea_raster::raster::rect;
use aurea_raster::raster::round_rect;
use aurea_raster::raster::stroke;
use core::mem;

#[allow(clippy::too_many_arguments)]
pub(crate) fn render(
    item: &DisplayItem,
    buf: &mut Band<'_>,
    scratch_path: &mut PathScratch,
    scratch_row: &mut ImageScratch,
    bw: u32,
    clip: ClipBox,
) -> AureaResult<()> {
    if clip.is_empty() {
        return Ok(());
    }
    // opacity does not fade a clear
    if let DrawCommand::Clear(color) = &item.command {
        rect::clear(&item.bounds, pixel::color_to_u32(*color), buf, bw, clip);
        return Ok(());
    }
    let alpha = item.opacity.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return Ok(());
    }
    match &item.command {
        DrawCommand::Backdrop(bounds, effects) => {
            // buf holds the whole frame, so every row an effect reads is in it
            let rows = u32::try_from(buf.len()).unwrap_or(u32::MAX) / bw.max(1);
            effect::backdrop(
                effects,
                *bounds,
                buf,
                (bw, rows),
                clip,
                &mut scratch_row.effect,
            );
        }
        DrawCommand::DrawColumns(x, wide, spans, color) => {
            let color = pixel::fade_color(*color, alpha);
            columns::draw(*x, *wide, spans, color, item.blend_mode, buf, bw, clip);
        }
        DrawCommand::DrawRect(rect, paint) => {
            rect::draw(
                rect,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawRoundRect(rect, radius, paint) => {
            round_rect::draw(
                *rect,
                *radius,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawShadow(rect, radius, blur, color) => {
            round_rect::shadow(
                *rect,
                *radius,
                *blur,
                pixel::fade_color(*color, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawCircle(center, radius, paint) => {
            circle::draw_cached(
                *center,
                *radius,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
                &mut scratch_path.circles,
            );
        }
        DrawCommand::DrawPath(path, paint) => {
            draw_path(
                path,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                scratch_path,
                bw,
                clip,
            )?;
        }
        DrawCommand::DrawGlyphMask(mask, origin, color) => {
            glyph::draw_blended(
                mask,
                *origin,
                pixel::fade_color(*color, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawImageQuad(image, src, quad, sampling) => {
            image::draw_quad(
                image,
                *src,
                *quad,
                quad_bounds(quad),
                *sampling,
                item.blend_mode,
                alpha,
                buf,
                &mut scratch_row.draw,
                true,
                bw,
                clip,
            );
        }
        DrawCommand::DrawImageRect(image, dest, sampling) => {
            let src = Rect::new(0.0, 0.0, image.width as f32, image.height as f32);
            image::draw(
                image,
                src,
                *dest,
                *sampling,
                item.blend_mode,
                alpha,
                buf,
                &mut scratch_row.draw,
                bw,
                clip,
            );
        }
        DrawCommand::DrawYuv(image, dest, quad) => {
            let image = &image.image_to_draw()?;
            let src = Rect::new(0.0, 0.0, image.width as f32, image.height as f32);
            let (mode, scratch) = (item.blend_mode, &mut scratch_row.draw);
            let smooth = Sampling::Smooth;
            if let Some(quad) = quad {
                image::draw_quad(
                    image, src, *quad, *dest, smooth, mode, alpha, buf, scratch, true, bw, clip,
                );
            } else {
                image::draw(
                    image, src, *dest, smooth, mode, alpha, buf, scratch, bw, clip,
                );
            }
        }
        DrawCommand::DrawImageRegion(image, src, dest, sampling) => {
            image::draw(
                image,
                *src,
                *dest,
                *sampling,
                item.blend_mode,
                alpha,
                buf,
                &mut scratch_row.draw,
                bw,
                clip,
            );
        }
        DrawCommand::ShadeRect(rect, shade) => {
            let (mode, places) = (item.blend_mode, &mut scratch_row.places);
            gradient::fill_rect(shade, *rect, Over { alpha, mode }, buf, bw, clip, places);
        }
        DrawCommand::ShadePath(path, shade) => {
            let mode = item.blend_mode;
            gradient::fill_path(
                shade,
                path,
                Over { alpha, mode },
                buf,
                bw,
                clip,
                scratch_path,
            );
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_path(
    path: &Path,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    scratch_path: &mut PathScratch,
    bw: u32,
    clip: ClipBox,
) -> AureaResult<()> {
    if paint.style == PaintStyle::Stroke {
        let reused = mem::take(&mut scratch_path.outline);
        let outline = stroke::outline_path(
            path,
            &stroke::StrokeStyle::of(paint),
            reused,
            &mut scratch_path.stroke,
        );
        let drawn = fill_path(&outline, paint, mode, buf, scratch_path, bw, clip);
        scratch_path.outline = outline.commands;
        return drawn;
    }

    fill_path(path, paint, mode, buf, scratch_path, bw, clip)
}

fn fill_path(
    path: &Path,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    scratch_path: &mut PathScratch,
    bw: u32,
    clip: ClipBox,
) -> AureaResult<()> {
    fill::fill_path(path, paint.brush.color(), mode, buf, bw, clip, scratch_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Pixel tests for display items: shapes, strokes, images, gradients and alpha.

    use crate::cpu::{H, RED, W, dump, px, render, stroke};

    use crate::{
        Color, DrawingContext, Image, LinearGradient, Paint, Path, PathCommand, Point,
        RadialGradient, Rect, Sampling, Transform,
    };
    use core::f32::consts::{FRAC_PI_2, TAU};

    #[test]
    fn affine_images_preserve_orientation_and_source_regions() {
        let image = Image::new(
            (2, 2),
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        let rotated = render(|ctx| {
            ctx.set_sampling(Sampling::Nearest).unwrap();
            ctx.transform(Transform::rotate(FRAC_PI_2).multiply(Transform::translate(4.0, 2.0)))
                .unwrap();
            ctx.draw_image(&image, Point::new(0.0, 0.0)).unwrap();
        });
        let pixel = |pixels: &[u32], x: usize, y: usize| pixels[y * W as usize + x];
        assert_eq!(pixel(&rotated, 3, 2), 0xffff0000);
        assert_eq!(pixel(&rotated, 3, 3), 0xff00ff00);
        assert_eq!(pixel(&rotated, 2, 2), 0xff0000ff);
        assert_eq!(pixel(&rotated, 2, 3), 0xffffffff);
        assert_eq!(pixel(&rotated, 4, 2), 0);
        let reflected = render(|ctx| {
            ctx.set_sampling(Sampling::Nearest).unwrap();
            ctx.transform(Transform::scale(-1.0, 1.0).multiply(Transform::translate(4.0, 2.0)))
                .unwrap();
            ctx.draw_image_region(
                &image,
                Rect::new(0.0, 0.0, 2.0, 1.0),
                Rect::new(0.0, 0.0, 2.0, 1.0),
            )
            .unwrap();
        });
        assert_eq!(pixel(&reflected, 3, 2), 0xffff0000);
        assert_eq!(pixel(&reflected, 2, 2), 0xff00ff00);
    }

    #[test]
    fn a_stroke_is_as_wide_as_it_was_asked_to_be() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(4.0, 16.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(28.0, 16.0)));

        let buf = render(|ctx| {
            ctx.draw_path(&path, &stroke(RED, 6.0)).expect("draw_path");
        });

        let covered = (0..H).filter(|y| px(&buf, 16, *y) >> 24 != 0).count();
        assert!(
            (5..=8).contains(&covered),
            "a 6px stroke covered {covered} rows{}",
            dump(&buf)
        );
    }

    #[test]
    fn a_gradient_moves_with_its_rect() {
        let gradient = LinearGradient::new(Point::new(0.0, 0.0), Point::new(8.0, 0.0))
            .stop(0.0, RED)
            .stop(1.0, Color::rgb(0, 0, 255));

        let buf = render(|ctx| {
            ctx.translate(16.0, 8.0).expect("translate");
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 8.0, 8.0),
                &Paint::new().brush(gradient.clone()),
            )
            .expect("gradient");
        });

        assert_ne!(
            px(&buf, 18, 10) >> 24,
            0,
            "gradient should be here{}",
            dump(&buf)
        );
        assert_eq!(
            px(&buf, 2, 2) >> 24,
            0,
            "and not at the origin{}",
            dump(&buf)
        );

        let left = px(&buf, 17, 11);
        let right = px(&buf, 23, 11);
        assert!(
            (left >> 16) & 0xFF > (right >> 16) & 0xFF,
            "left {left:#010x} should be redder than right {right:#010x}"
        );
    }

    #[test]
    fn a_radial_gradient_moves_and_scales_with_the_transform() {
        let gradient = RadialGradient::new(Point::new(4.0, 4.0), 4.0)
            .stop(0.0, RED)
            .stop(1.0, Color::rgb(0, 0, 255));

        let buf = render(|ctx| {
            ctx.translate(12.0, 12.0).expect("translate");
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 8.0, 8.0),
                &Paint::new().brush(gradient.clone()),
            )
            .expect("gradient");
        });

        let centre = px(&buf, 16, 16);
        assert!(
            (centre >> 16) & 0xFF > 128,
            "the middle should be near the first stop, got {centre:#010x}{}",
            dump(&buf)
        );
    }

    /// `path` with every point mapped by hand, so it needs no help from the recorder.
    fn mapped(path: &Path, map: impl Fn(Point) -> Point) -> Path {
        let mut out = Path::new();
        for command in &path.commands {
            out.commands.push(match *command {
                PathCommand::MoveTo(p) => PathCommand::MoveTo(map(p)),
                PathCommand::LineTo(p) => PathCommand::LineTo(map(p)),
                PathCommand::QuadTo(c, p) => PathCommand::QuadTo(map(c), map(p)),
                PathCommand::CubicTo(a, b, p) => PathCommand::CubicTo(map(a), map(b), map(p)),
                PathCommand::Close => PathCommand::Close,
            });
        }
        out
    }

    fn alpha(buf: &[u32], x: u32, y: u32) -> u32 {
        px(buf, x, y) >> 24
    }

    fn stretch(p: Point) -> Point {
        Point::new(p.x * 2.0, p.y)
    }

    #[test]
    fn a_circle_stretched_sideways_is_the_ellipse() {
        let mut circle = Path::new();
        circle.arc(Point::new(8.0, 16.0), 8.0, (0.0, TAU), false);
        circle.commands.push(PathCommand::Close);
        let drawn = render(|ctx| {
            ctx.scale(2.0, 1.0).expect("scale");
            ctx.draw_circle(Point::new(8.0, 16.0), 8.0, &Paint::new().color(RED))
                .expect("circle");
        });
        let direct = render(|ctx| {
            ctx.draw_path(&mapped(&circle, stretch), &Paint::new().color(RED))
                .expect("path");
        });
        assert_eq!(drawn, direct);
        // 16 wide, 8 tall around (16, 16): inside along x, outside along y
        assert_ne!(alpha(&drawn, 29, 16), 0, "{}", dump(&drawn));
        assert_eq!(alpha(&drawn, 16, 26), 0);
    }

    #[test]
    fn a_round_rect_stretched_sideways_matches_its_path() {
        let rect = Rect::new(1.0, 4.0, 14.0, 20.0);
        let paint = Paint::new().color(RED);
        let drawn = render(|ctx| {
            ctx.scale(2.0, 1.0).expect("scale");
            ctx.draw_round_rect(rect, 6.0, &paint).expect("round rect");
        });
        let direct = render(|ctx| {
            ctx.draw_path(&mapped(&Path::rounded_rect(rect, 6.0), stretch), &paint)
                .expect("path");
        });
        assert_eq!(drawn, direct);
    }

    #[test]
    fn a_sheared_circle_is_the_sheared_path() {
        let mut circle = Path::new();
        circle.arc(Point::new(12.0, 12.0), 6.0, (0.0, TAU), false);
        circle.commands.push(PathCommand::Close);
        let shear = Transform {
            m21: 0.8,
            ..Transform::identity()
        };
        let drawn = render(|ctx| {
            ctx.transform(shear).expect("shear");
            ctx.draw_circle(Point::new(12.0, 12.0), 6.0, &Paint::new().color(RED))
                .expect("circle");
        });
        let direct = render(|ctx| {
            ctx.draw_path(
                &mapped(&circle, |p| shear.map_point(p)),
                &Paint::new().color(RED),
            )
            .expect("path");
        });
        assert_eq!(drawn, direct);
    }

    /// Two-stop gradient from red to blue: the red channel is `255 * (1 - t)`.
    fn red_to_blue(start: Point, end: Point) -> LinearGradient {
        LinearGradient::new(start, end)
            .stop(0.0, RED)
            .stop(1.0, Color::rgb(0, 0, 255))
    }

    fn red_of(buf: &[u32], x: u32, y: u32) -> f32 {
        ((px(buf, x, y) >> 16) & 0xff) as f32
    }

    #[test]
    fn a_stretched_linear_gradient_is_sampled_in_local_space() {
        let (start, end) = (Point::new(0.0, 0.0), Point::new(14.0, 14.0));
        let gradient = red_to_blue(start, end);
        let buf = render(|ctx| {
            ctx.scale(2.0, 1.0).expect("scale");
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 15.0, 30.0),
                &Paint::new().brush(gradient.clone()),
            )
            .expect("gradient");
        });
        let (dx, dy) = (end.x - start.x, end.y - start.y);
        for (x, y) in [
            (2_u32, 2_u32),
            (20, 4),
            (6, 20),
            (28, 26),
            (10, 10),
            (24, 24),
        ] {
            let (lx, ly) = ((x as f32 + 0.5) / 2.0, y as f32 + 0.5);
            let t =
                (((lx - start.x) * dx + (ly - start.y) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            let want = 255.0 * (1.0 - t);
            assert!(
                (red_of(&buf, x, y) - want).abs() <= 6.0,
                "({x}, {y}): {} against {want}",
                red_of(&buf, x, y)
            );
        }
    }

    #[test]
    fn a_stretched_radial_gradient_is_sampled_in_local_space() {
        let gradient = RadialGradient::new(Point::new(8.0, 16.0), 8.0)
            .with_stops(red_to_blue(Point::default(), Point::default()).stops());
        let buf = render(|ctx| {
            ctx.scale(2.0, 1.0).expect("scale");
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 16.0, 32.0),
                &Paint::new().brush(gradient.clone()),
            )
            .expect("gradient");
        });
        // the same local distance along x and y gives the same value; the pixels are not equal
        // distances from the centre in the device
        for (x, y) in [
            (16_u32, 16_u32),
            (22, 16),
            (16, 22),
            (10, 13),
            (28, 6),
            (4, 28),
        ] {
            let (lx, ly) = ((x as f32 + 0.5) / 2.0, y as f32 + 0.5);
            let d = ((lx - 8.0) * (lx - 8.0) + (ly - 16.0) * (ly - 16.0)).sqrt() / 8.0;
            let want = 255.0 * (1.0 - d.clamp(0.0, 1.0));
            assert!(
                (red_of(&buf, x, y) - want).abs() <= 3.0,
                "({x}, {y}): {} against {want}",
                red_of(&buf, x, y)
            );
        }
    }

    #[test]
    fn a_collapsed_transform_draws_nothing() {
        let gradient = red_to_blue(Point::new(0.0, 0.0), Point::new(8.0, 0.0));
        let buf = render(|ctx| {
            ctx.scale(0.0, 1.0).expect("scale");
            let area = Rect::new(0.0, 0.0, 16.0, 16.0);
            let paint = Paint::new().color(RED);
            ctx.draw_circle(Point::new(8.0, 8.0), 8.0, &paint)
                .expect("circle");
            ctx.draw_round_rect(area, 4.0, &paint).expect("round rect");
            ctx.draw_shadow(area, 4.0, 3.0, RED).expect("shadow");
            ctx.draw_rect(area, &Paint::new().brush(gradient.clone()))
                .expect("linear");
            ctx.draw_rect(
                area,
                &Paint::new().brush(
                    RadialGradient::new(Point::new(8.0, 8.0), 8.0).with_stops(gradient.stops()),
                ),
            )
            .expect("radial");
        });
        assert!(buf.iter().all(|&p| p == 0), "{}", dump(&buf));
    }

    fn shadow_alpha(buf: &[u32], x: u32, y: u32) -> i32 {
        alpha(buf, x, y) as i32
    }

    #[test]
    fn a_quarter_turned_shadow_keeps_its_blur() {
        let (rect, radius, blur) = (Rect::new(6.0, 11.0, 20.0, 10.0), 3.0, 3.0);
        let black = Color::rgb(0, 0, 0);
        // turned about (16, 16): 20 by 10 becomes 10 by 20
        let turned = render(|ctx| {
            ctx.translate(16.0, 16.0).expect("translate");
            ctx.rotate(FRAC_PI_2).expect("rotate");
            ctx.translate(-16.0, -16.0).expect("translate");
            ctx.draw_shadow(rect, radius, blur, black).expect("shadow");
        });
        let upright = render(|ctx| {
            ctx.draw_shadow(Rect::new(11.0, 6.0, 10.0, 20.0), radius, blur, black)
                .expect("shadow");
        });
        for (a, b) in turned.iter().zip(&upright) {
            assert!((*a >> 24).abs_diff(*b >> 24) <= 1);
        }
        // blurred: a pixel just past the edge is neither clear nor solid
        let soft = shadow_alpha(&turned, 22, 16);
        assert!(soft > 0 && soft < 255, "{soft}");
    }

    #[test]
    fn a_shadow_turned_off_the_axes_is_still_blurred_and_symmetric() {
        // a circle, so every turn about its centre leaves it as it was
        let (rect, blur) = (Rect::new(8.0, 8.0, 16.0, 16.0), 4.0);
        let black = Color::rgb(0, 0, 0);
        let still = render(|ctx| {
            ctx.draw_shadow(rect, 8.0, blur, black).expect("shadow");
        });
        let turned = render(|ctx| {
            ctx.translate(16.0, 16.0).expect("translate");
            ctx.rotate(0.5).expect("rotate");
            ctx.translate(-16.0, -16.0).expect("translate");
            ctx.draw_shadow(rect, 8.0, blur, black).expect("shadow");
        });
        for y in 0..H {
            for x in 0..W {
                let (a, b) = (shadow_alpha(&still, x, y), shadow_alpha(&turned, x, y));
                assert!((a - b).abs() <= 4, "({x}, {y}): {a} against {b}");
            }
        }
        let edge = shadow_alpha(&turned, 27, 16);
        assert!(edge > 0 && edge < 255, "blurred edge, got {edge}");
    }

    #[test]
    fn a_stretched_shadow_is_blurred_and_mirror_symmetric() {
        let buf = render(|ctx| {
            ctx.translate(8.0, 0.0).expect("translate");
            ctx.scale(1.0, 0.5).expect("scale");
            ctx.draw_shadow(Rect::new(0.0, 16.0, 16.0, 16.0), 4.0, 3.0, RED)
                .expect("shadow");
            ctx.scale(1.0, 1.0).expect("scale");
        });
        for y in 0..H {
            for x in 0..W / 2 {
                let (a, b) = (shadow_alpha(&buf, 8 + x, y), shadow_alpha(&buf, 23 - x, y));
                assert!((a - b).abs() <= 2, "({x}, {y}): {a} against {b}");
            }
        }
        assert!(
            buf.iter().any(|&p| (1..255).contains(&(p >> 24))),
            "{}",
            dump(&buf)
        );
    }

    #[test]
    fn reflected_columns_paint_the_pixels_of_the_reflected_rects() {
        let spans = [(2.0, 10.0), (4.0, 30.0), (12.0, 20.0)];
        let (x, width) = (3.0, 7.0);
        for flip in [false, true] {
            let place = |ctx: &mut dyn DrawingContext| {
                if flip {
                    ctx.translate(W as f32, 0.0).expect("translate");
                    ctx.scale(-1.0, 1.0).expect("scale");
                }
            };
            let columns = render(|ctx| {
                place(ctx);
                ctx.draw_columns(x, width, &spans, RED).expect("columns");
            });
            let rects = render(|ctx| {
                place(ctx);
                for (i, &(top, bottom)) in spans.iter().enumerate() {
                    let left = x + i as f32 * width;
                    ctx.draw_rect(
                        Rect::new(left, top, width, bottom - top),
                        &Paint::new().color(RED),
                    )
                    .expect("rect");
                }
            });
            assert!(
                columns.iter().any(|&p| p != 0),
                "flip {flip}{}",
                dump(&columns)
            );
            assert_eq!(columns, rects, "flip {flip}");
        }
    }

    #[test]
    fn a_clip_over_the_last_reflected_column_keeps_that_column() {
        let spans = [(2.0, 10.0), (4.0, 30.0), (12.0, 20.0)];
        let draw = |ctx: &mut dyn DrawingContext, rects: bool| {
            ctx.translate(W as f32, 0.0).expect("translate");
            ctx.scale(-1.0, 1.0).expect("scale");
            // the local columns 3..10, 10..17, 17..24; this clip touches only the last
            ctx.clip_rect(Rect::new(18.0, 0.0, 4.0, 32.0))
                .expect("clip");
            if rects {
                for (i, &(top, bottom)) in spans.iter().enumerate() {
                    let rect = Rect::new(3.0 + i as f32 * 7.0, top, 7.0, bottom - top);
                    ctx.draw_rect(rect, &Paint::new().color(RED)).expect("rect");
                }
            } else {
                ctx.draw_columns(3.0, 7.0, &spans, RED).expect("columns");
            }
        };
        let columns = render(|ctx| draw(ctx, false));
        assert_eq!(columns, render(|ctx| draw(ctx, true)));
        assert!(columns.iter().any(|&p| p != 0));
    }
}
