//! One display item: the command to the shape that draws it.

use crate::cpu::raster::effect;
use crate::cpu::raster::image::ImageScratch;
use crate::scene::command::DrawCommand;
use crate::scene::command::quad_bounds;
use crate::scene::display_list::DisplayItem;
use aurea_foundation::AureaResult;
use aurea_math::floor;
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::circle;
use aurea_raster::raster::fill::{self, PathScratch};
use aurea_raster::raster::glyph;
use aurea_raster::raster::gradient;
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
            let paint = Paint::new().color(pixel::fade_color(*color, alpha));
            // Start at the first column the clip reaches. Stop past its right edge.
            let first = floor((clip.left() - x) / wide).max(0.0);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            for (i, (top, bottom)) in spans.iter().enumerate().skip(first as usize) {
                let left = x + i as f32 * wide;
                if left >= clip.right() {
                    break;
                }
                let bar = Rect::new(left, *top, *wide, bottom - top);
                rect::draw(&bar, &paint, item.blend_mode, buf, bw, clip);
            }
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
            circle::draw(
                *center,
                *radius,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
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
        DrawCommand::FillLinearGradient(grad, rect) => {
            let faded;
            let grad = if alpha < 1.0 {
                faded = gradient::fade_linear(grad, alpha);
                &faded
            } else {
                grad
            };
            gradient::fill_linear(
                grad,
                *rect,
                item.blend_mode,
                buf,
                bw,
                clip,
                &mut scratch_row.ramp,
            );
        }
        DrawCommand::FillRadialGradient(grad, rect) => {
            let faded;
            let grad = if alpha < 1.0 {
                faded = gradient::fade_radial(grad, alpha);
                &faded
            } else {
                grad
            };
            gradient::fill_radial(grad, *rect, item.blend_mode, buf, bw, clip);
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
    fill::fill_path(path, paint.color, mode, buf, bw, clip, scratch_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Pixel tests for display items: shapes, strokes, images, gradients and alpha.

    use crate::cpu::{H, RED, W, assert_px, dump, fill, opaque, px, render, render_scaled, stroke};
    use crate::vector::append_path_data;
    use crate::{Color, Image, LineCap, Path, PathCommand, Point, Rect, Sampling, Transform};
    use core::f32::consts::FRAC_PI_2;

    #[test]
    fn affine_images_preserve_orientation_and_source_regions() {
        let image = Image::new(
            2,
            2,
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
    fn intrinsic_images_follow_nonuniform_scale() {
        let image = Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        let pixel = |pixels: &[u32], x: usize, y: usize| pixels[y * W as usize + x];
        let scaled = render(|ctx| {
            ctx.set_sampling(Sampling::Nearest).unwrap();
            ctx.scale(2.0, 1.0).unwrap();
            ctx.draw_image(&image, Point::new(1.0, 2.0)).unwrap();
        });
        assert_eq!(pixel(&scaled, 2, 2), 0xffff0000);
        assert_eq!(pixel(&scaled, 5, 2), 0xff00ff00);
        assert_eq!(pixel(&scaled, 6, 2), 0);
    }

    #[test]
    fn draw_rect_fills_its_geometry_and_nothing_else() {
        let buf = render(|ctx| {
            ctx.draw_rect(Rect::new(8.0, 8.0, 8.0, 8.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 8, 8, opaque(RED));
        assert_px(&buf, 15, 15, opaque(RED));
        assert_px(&buf, 7, 8, 0);
        assert_px(&buf, 16, 8, 0);
    }

    #[test]
    fn clear_covers_the_whole_surface() {
        let buf = render(|ctx| {
            ctx.clear(RED).expect("clear");
        });

        assert_px(&buf, 0, 0, opaque(RED));
        assert_px(&buf, W - 1, H - 1, opaque(RED));
    }

    #[test]
    fn draw_circle_fills_its_centre_and_misses_its_corners() {
        let buf = render(|ctx| {
            ctx.draw_circle(Point::new(16.0, 16.0), 8.0, &fill(RED))
                .expect("draw_circle");
        });

        assert_px(&buf, 16, 16, opaque(RED));
        assert_eq!(
            px(&buf, 0, 0) >> 24,
            0,
            "corner should be untouched{}",
            dump(&buf)
        );
    }

    #[test]
    fn alpha_blends_against_the_backdrop() {
        let buf = render(|ctx| {
            ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
            ctx.set_alpha(0.5).expect("set_alpha");
            ctx.draw_rect(Rect::new(8.0, 8.0, 8.0, 8.0), &fill(RED))
                .expect("draw_rect");
        });

        let mid = px(&buf, 12, 12);
        let red = (mid >> 16) & 0xFF;
        assert!(
            (150..=210).contains(&red),
            "half-alpha red over black should be partially blended, got {mid:#010x}{}",
            dump(&buf)
        );
    }

    #[test]
    fn zero_alpha_draws_nothing() {
        let buf = render(|ctx| {
            ctx.set_alpha(0.0).expect("set_alpha");
            ctx.draw_rect(Rect::new(8.0, 8.0, 8.0, 8.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 12, 12, 0);
    }

    #[test]
    fn alpha_applies_to_circles_too() {
        let circle = render(|ctx| {
            ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
            ctx.set_alpha(0.5).expect("set_alpha");
            ctx.draw_circle(Point::new(16.0, 16.0), 8.0, &fill(RED))
                .expect("draw_circle");
        });
        let red = (px(&circle, 16, 16) >> 16) & 0xFF;
        assert!(
            (150..=210).contains(&red),
            "half-alpha circle should be partially blended, got {red}{}",
            dump(&circle)
        );
    }

    #[test]
    fn a_stroked_line_is_a_band_not_a_filled_shape() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(4.0, 16.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(28.0, 16.0)));

        let buf = render(|ctx| {
            ctx.draw_path(&path, &stroke(RED, 4.0)).expect("draw_path");
        });

        assert_ne!(px(&buf, 16, 16) >> 24, 0, "the line itself{}", dump(&buf));
        assert_eq!(
            px(&buf, 16, 4) >> 24,
            0,
            "well above the line{}",
            dump(&buf)
        );
        assert_eq!(
            px(&buf, 16, 28) >> 24,
            0,
            "well below the line{}",
            dump(&buf)
        );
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
    fn a_right_angle_join_has_no_hole() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(6.0, 8.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(20.0, 8.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(20.0, 24.0)));

        let buf = render(|ctx| {
            ctx.draw_path(&path, &stroke(RED, 6.0)).expect("draw_path");
        });

        assert_ne!(px(&buf, 20, 8) >> 24, 0, "the corner itself{}", dump(&buf));
        assert_ne!(
            px(&buf, 19, 9) >> 24,
            0,
            "just inside the corner{}",
            dump(&buf)
        );
    }

    #[test]
    fn draw_line_produces_a_line() {
        let buf = render(|ctx| {
            ctx.draw_line(4.0, 4.0, 28.0, 28.0, &stroke(RED, 3.0))
                .expect("draw_line");
        });

        assert_ne!(px(&buf, 16, 16) >> 24, 0, "on the diagonal{}", dump(&buf));
        assert_eq!(px(&buf, 4, 28) >> 24, 0, "off the diagonal{}", dump(&buf));
    }

    #[test]
    fn a_diagonal_stroke_is_antialiased() {
        let buf = render(|ctx| {
            ctx.draw_line(4.0, 4.0, 28.0, 28.0, &stroke(RED, 3.0))
                .expect("draw_line");
        });

        let partial = buf
            .iter()
            .filter(|&&p| {
                let a = p >> 24;
                a > 0 && a < 255
            })
            .count();
        assert!(
            partial > 4,
            "expected soft edges, got {partial}{}",
            dump(&buf)
        );
    }

    #[test]
    fn a_stroked_rect_path_leaves_its_middle_empty() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(8.0, 8.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(24.0, 8.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(24.0, 24.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(8.0, 24.0)));
        path.commands.push(PathCommand::Close);

        let buf = render(|ctx| {
            ctx.draw_path(&path, &stroke(RED, 2.0)).expect("draw_path");
        });

        assert_ne!(px(&buf, 8, 16) >> 24, 0, "the left edge{}", dump(&buf));
        assert_eq!(px(&buf, 16, 16) >> 24, 0, "the middle{}", dump(&buf));
    }

    #[test]
    fn a_filled_path_is_still_filled() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(8.0, 8.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(24.0, 8.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(24.0, 24.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(8.0, 24.0)));
        path.commands.push(PathCommand::Close);

        let buf = render(|ctx| {
            ctx.draw_path(&path, &fill(RED)).expect("draw_path");
        });

        assert_ne!(px(&buf, 16, 16) >> 24, 0, "the middle{}", dump(&buf));
    }

    #[test]
    fn a_gradient_moves_with_its_rect() {
        use crate::{GradientStop, LinearGradient};

        let gradient = LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(8.0, 0.0),
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: RED,
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(0, 0, 255),
                },
            ],
        };

        let buf = render(|ctx| {
            ctx.translate(16.0, 8.0).expect("translate");
            ctx.fill_linear_gradient(&gradient, Rect::new(0.0, 0.0, 8.0, 8.0))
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
    fn a_fade_reaches_both_end_colours() {
        use crate::{GradientStop, LinearGradient};

        let (from, to) = (Color::rgb(255, 255, 255), Color::rgb(0, 0, 0));
        let gradient = LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(0.0, H as f32),
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: from,
                },
                GradientStop {
                    offset: 1.0,
                    color: to,
                },
            ],
        };
        let buf = render(|ctx| {
            ctx.fill_linear_gradient(&gradient, Rect::new(0.0, 0.0, 4.0, H as f32))
                .expect("gradient");
        });
        assert_eq!(px(&buf, 1, 0), 0xFFFF_FFFF);
        assert_eq!(px(&buf, 1, H - 1), 0xFF00_0000);
    }

    #[test]
    fn a_radial_gradient_moves_and_scales_with_the_transform() {
        use crate::{GradientStop, RadialGradient};

        let gradient = RadialGradient {
            center: Point::new(4.0, 4.0),
            radius: 4.0,
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: RED,
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(0, 0, 255),
                },
            ],
        };

        let buf = render(|ctx| {
            ctx.translate(12.0, 12.0).expect("translate");
            ctx.fill_radial_gradient(&gradient, Rect::new(0.0, 0.0, 8.0, 8.0))
                .expect("gradient");
        });

        let centre = px(&buf, 16, 16);
        assert!(
            (centre >> 16) & 0xFF > 128,
            "the middle should be near the first stop, got {centre:#010x}{}",
            dump(&buf)
        );
    }

    #[test]
    fn an_image_moves_with_the_transform() {
        use crate::Image;

        let image = Image::new(4, 4, vec![255u8; 4 * 4 * 4]);

        let buf = render(|ctx| {
            ctx.translate(10.0, 10.0).expect("translate");
            ctx.draw_image(&image, Point::new(0.0, 0.0))
                .expect("draw_image");
        });

        assert_ne!(
            px(&buf, 11, 11) >> 24,
            0,
            "image should be here{}",
            dump(&buf)
        );
        assert_eq!(
            px(&buf, 1, 1) >> 24,
            0,
            "and not at the origin{}",
            dump(&buf)
        );
    }

    #[test]
    fn a_scaled_image_covers_more_ground() {
        use crate::Image;

        let image = Image::new(4, 4, vec![255u8; 4 * 4 * 4]);

        let plain = render(|ctx| {
            ctx.draw_image(&image, Point::new(2.0, 2.0))
                .expect("draw_image");
        });
        let scaled = render(|ctx| {
            ctx.scale(2.0, 2.0).expect("scale");
            ctx.draw_image(&image, Point::new(1.0, 1.0))
                .expect("draw_image");
        });

        let covered = |b: &[u32]| b.iter().filter(|&&p| p >> 24 != 0).count();
        assert!(
            covered(&scaled) > covered(&plain),
            "scaled {} vs plain {}",
            covered(&scaled),
            covered(&plain)
        );
    }

    /// A short plus keeps its bars: 3 px long at 1x, 6 px at 2x, with butt ends.
    #[test]
    fn a_short_plus_keeps_its_bars_at_small_scales() {
        let mut path = Path::new();
        append_path_data("M8 8 H11 M9.5 6.5 V9.5", &mut path).expect("path");
        for scale in [1_u32, 2] {
            for width in [1.25_f32, 1.5] {
                let buf = render_scaled(scale as f32, |ctx| {
                    ctx.draw_path(&path, &stroke(RED, width))
                        .expect("draw_path");
                });
                let inked = |x: u32, y: u32| px(&buf, x, y) >> 24 >= 128;
                let (row, col) = (8 * scale, 9 * scale);
                for x in 8 * scale..11 * scale {
                    assert!(inked(x, row), "bar at x {x}, {width}x{scale}{}", dump(&buf));
                }
                for y in 7 * scale..9 * scale {
                    assert!(inked(col, y), "bar at y {y}, {width}x{scale}{}", dump(&buf));
                }
                assert!(!inked(8 * scale - 1, row) && !inked(11 * scale, row));
                assert!(!inked(col, 5 * scale) && !inked(col, 11 * scale));
            }
        }
    }

    /// A zero-length subpath is a dot only when it has a cap to make one.
    #[test]
    fn a_zero_length_subpath_is_a_dot_only_with_a_cap() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(16.0, 16.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(16.0, 16.0)));
        let dot = |cap: LineCap| {
            render(|ctx| {
                ctx.draw_path(&path, &stroke(RED, 4.0).line_cap(cap))
                    .expect("draw_path");
            })
        };

        assert_eq!(px(&dot(LineCap::Butt), 16, 16) >> 24, 0);
        let round = dot(LineCap::Round);
        assert_ne!(px(&round, 16, 16) >> 24, 0, "{}", dump(&round));
        assert_eq!(px(&round, 13, 13) >> 24, 0, "a round dot has no corners");
        let square = dot(LineCap::Square);
        assert_ne!(px(&square, 14, 14) >> 24, 0, "{}", dump(&square));
    }
}
