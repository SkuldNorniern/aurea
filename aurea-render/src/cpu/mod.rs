//! CPU raster backend: [`CpuRasterizer`] draws display lists, repainting only what changed.

mod bands;
mod counters;
mod damage;
mod pool;
pub mod raster;
pub mod rasterizer;
mod tiles;

#[cfg(feature = "std")]
pub use crate::recording::warm_text;
pub use crate::recording::{
    RecordingContext, face_data, font_covers, font_metrics, glyph_coverage, glyph_ink_rows,
    glyph_outline, layout_text, measure_text, shape_text,
};
pub use crate::scene::hit_test::{self, *};
pub use aurea_raster::clip::ClipBox;
pub use counters::{CommandKind, FrameCounters, KindTiming};
pub use rasterizer::*;

#[cfg(test)]
mod conformance_tests {
    //! Pixel-level conformance tests for the CPU rasterizer.

    use crate::vector::append_path_data;
    use crate::{
        Color, CpuRasterizer, DrawingContext, Image, LineCap, Paint, PaintStyle, Path, PathCommand,
        Point, Rect, Renderer, Sampling, Surface, SurfaceInfo, Transform,
    };
    use alloc::sync::Arc;
    use core::f32::consts::{FRAC_PI_2, FRAC_PI_4};
    use core::sync::atomic::{AtomicUsize, Ordering};

    use aurea_math::round;

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn f32_to_u32(v: f32) -> u32 {
        round(v).max(0.0) as u32
    }

    const W: u32 = 32;
    const H: u32 = 32;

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
    fn changing_image_orientation_repaints_equal_bounds() {
        let image = Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        );
        let mut renderer = CpuRasterizer::new(W, H);
        for (angle, translation, expected) in [
            (FRAC_PI_2, (4.0, 2.0), 0xffff0000),
            (-FRAC_PI_2, (2.0, 4.0), 0xffffffff),
        ] {
            {
                let mut ctx = renderer.begin_frame().unwrap();
                ctx.set_sampling(Sampling::Nearest).unwrap();
                ctx.transform(
                    Transform::rotate(angle)
                        .multiply(Transform::translate(translation.0, translation.1)),
                )
                .unwrap();
                ctx.draw_image(&image, Point::new(0.0, 0.0)).unwrap();
            }
            renderer.end_frame().unwrap();
            assert_eq!(
                renderer.pixels()[2 * W as usize + 3],
                expected,
                "orientation must affect the cache key"
            );
        }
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

    fn render(draw: impl FnOnce(&mut dyn DrawingContext)) -> Vec<u32> {
        render_scaled(1.0, draw)
    }

    fn render_scaled(scale: f32, draw: impl FnOnce(&mut dyn DrawingContext)) -> Vec<u32> {
        let mut r = CpuRasterizer::new(W, H);
        let info = SurfaceInfo {
            width: f32_to_u32(W as f32 / scale),
            height: f32_to_u32(H as f32 / scale),
            scale_factor: scale,
            pixels: None,
        };
        r.init(Surface::Cpu, info).expect("init");
        {
            let mut ctx = r.begin_frame().expect("begin_frame");
            draw(ctx.as_mut());
        }
        r.end_frame().expect("end_frame");

        assert_eq!(r.get_buffer().2, W, "unexpected buffer width");
        r.pixels().to_vec()
    }

    fn px(buf: &[u32], x: u32, y: u32) -> u32 {
        buf[(y * W + x) as usize]
    }

    fn dump(buf: &[u32]) -> String {
        let mut s = String::from("\n");
        for y in 0..H {
            for x in 0..W {
                s.push(if px(buf, x, y) >> 24 == 0 { '.' } else { '#' });
            }
            s.push('\n');
        }
        s
    }

    fn assert_px(buf: &[u32], x: u32, y: u32, expected: u32) {
        let actual = px(buf, x, y);
        assert_eq!(
            actual,
            expected,
            "pixel ({x}, {y}) was {actual:#010x}, expected {expected:#010x}{}",
            dump(buf)
        );
    }

    fn opaque(color: Color) -> u32 {
        (0xFFu32 << 24)
            | (u32::from(color.r) << 16)
            | (u32::from(color.g) << 8)
            | u32::from(color.b)
    }

    const RED: Color = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };

    fn fill(color: Color) -> Paint {
        let mut p = Paint::new();
        p.color = color;
        p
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
    fn a_line_drawn_with_a_fill_paint_redraws_the_same_in_part() {
        // the line paint's style is left at fill on purpose, a line strokes either way
        let (w, h) = (480_u32, 300_u32);
        let scene = |ctx: &mut dyn DrawingContext, moved: f32| {
            ctx.clear(Color::rgb(10, 10, 14)).unwrap();
            let paint = Paint::new()
                .color(Color::rgb(90, 90, 110))
                .stroke_width(1.0);
            for i in 0..24 {
                let i = i as f32;
                ctx.draw_line(-300.0 + 40.0 * i, 600.0, 200.0 + 9.0 * i, -20.0, &paint)
                    .unwrap();
                ctx.draw_line(-500.0, 40.0 + 11.0 * i, 900.0, 25.0 + 13.0 * i, &paint)
                    .unwrap();
            }
            ctx.draw_rect(
                Rect::new(320.0 + moved, 120.0, 12.0, 12.0),
                &Paint::new().color(Color::rgb(250, 160, 40)),
            )
            .unwrap();
        };
        let frame = |r: &mut CpuRasterizer, moved: f32| {
            {
                let mut ctx = r.begin_frame().expect("begin_frame");
                scene(ctx.as_mut(), moved);
            }
            r.end_frame().expect("end_frame");
        };
        let mut partial = CpuRasterizer::new(w, h);
        for step in 0..10 {
            frame(&mut partial, step as f32);
        }
        let mut full = CpuRasterizer::new(w, h);
        frame(&mut full, 9.0);
        let wrong = partial
            .pixels()
            .iter()
            .zip(full.pixels())
            .filter(|(a, b)| {
                let (one, two) = (a.to_be_bytes(), b.to_be_bytes());
                one.iter().zip(two).any(|(x, y)| x.abs_diff(y) > 2)
            })
            .count();
        assert_eq!(wrong, 0);
        let background = full.pixels()[0];
        let lit = full.pixels().iter().filter(|p| **p != background).count();
        assert!(lit > 1000, "the lines are drawn, {lit} pixels");
    }

    #[test]
    fn scale_factor_maps_logical_geometry_to_physical_pixels() {
        let buf = render_scaled(2.0, |ctx| {
            ctx.draw_rect(Rect::new(2.0, 2.0, 4.0, 4.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 4, 4, opaque(RED));
        assert_px(&buf, 11, 11, opaque(RED));
        assert_px(&buf, 3, 4, 0);
        assert_px(&buf, 12, 4, 0);
    }

    #[test]
    fn translate_moves_drawn_pixels() {
        let buf = render(|ctx| {
            ctx.translate(8.0, 4.0).expect("translate");
            ctx.draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 8, 4, opaque(RED));
        assert_px(&buf, 11, 7, opaque(RED));
        assert_px(&buf, 0, 0, 0);
    }

    #[test]
    fn clip_rect_suppresses_pixels_outside_the_clip() {
        let buf = render(|ctx| {
            ctx.clip_rect(Rect::new(8.0, 8.0, 8.0, 8.0))
                .expect("clip_rect");
            ctx.draw_rect(Rect::new(0.0, 0.0, 32.0, 32.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 8, 8, opaque(RED));
        assert_px(&buf, 15, 15, opaque(RED));
        assert_px(&buf, 7, 7, 0);
        assert_px(&buf, 16, 16, 0);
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
    fn restore_undoes_clip_and_alpha() {
        let buf = render(|ctx| {
            ctx.save().expect("save");
            ctx.clip_rect(Rect::new(0.0, 0.0, 1.0, 1.0))
                .expect("clip_rect");
            ctx.set_alpha(0.0).expect("set_alpha");
            ctx.restore().expect("restore");
            ctx.draw_rect(Rect::new(8.0, 8.0, 8.0, 8.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 12, 12, opaque(RED));
    }

    #[test]
    fn nested_clips_intersect() {
        let buf = render(|ctx| {
            ctx.clip_rect(Rect::new(4.0, 4.0, 12.0, 12.0))
                .expect("clip_rect");
            ctx.clip_rect(Rect::new(8.0, 0.0, 12.0, 12.0))
                .expect("clip_rect");
            ctx.draw_rect(Rect::new(0.0, 0.0, 32.0, 32.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 8, 4, opaque(RED));
        assert_px(&buf, 15, 11, opaque(RED));
        assert_px(&buf, 7, 4, 0);
        assert_px(&buf, 8, 12, 0);
    }

    #[test]
    fn clip_applies_to_every_primitive() {
        let clip = Rect::new(12.0, 12.0, 8.0, 8.0);

        let circle = render(|ctx| {
            ctx.clip_rect(clip).expect("clip_rect");
            ctx.draw_circle(Point::new(16.0, 16.0), 14.0, &fill(RED))
                .expect("draw_circle");
        });
        assert_px(&circle, 16, 16, opaque(RED));
        assert_px(&circle, 16, 4, 0);

        let cleared = render(|ctx| {
            ctx.clip_rect(clip).expect("clip_rect");
            ctx.clear(RED).expect("clear");
        });
        assert_px(&cleared, 16, 16, opaque(RED));
        assert_px(&cleared, 0, 0, 0);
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
    fn translate_composes_with_the_scale_factor() {
        let buf = render_scaled(2.0, |ctx| {
            ctx.translate(4.0, 2.0).expect("translate");
            ctx.draw_rect(Rect::new(0.0, 0.0, 2.0, 2.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 8, 4, opaque(RED));
        assert_px(&buf, 11, 7, opaque(RED));
        assert_px(&buf, 7, 4, 0);
    }

    #[test]
    fn scale_transform_grows_drawn_geometry() {
        let buf = render(|ctx| {
            ctx.scale(2.0, 2.0).expect("scale");
            ctx.draw_rect(Rect::new(2.0, 2.0, 4.0, 4.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 4, 4, opaque(RED));
        assert_px(&buf, 11, 11, opaque(RED));
        assert_px(&buf, 3, 3, 0);
        assert_px(&buf, 12, 12, 0);
    }

    #[test]
    fn transform_moves_paths_and_circles_too() {
        let circle = render(|ctx| {
            ctx.translate(8.0, 8.0).expect("translate");
            ctx.draw_circle(Point::new(0.0, 0.0), 4.0, &fill(RED))
                .expect("draw_circle");
        });
        assert_px(&circle, 8, 8, opaque(RED));
        assert_eq!(
            px(&circle, 0, 0) >> 24,
            0,
            "origin should be clear{}",
            dump(&circle)
        );
    }

    #[test]
    fn restore_undoes_a_transform() {
        let buf = render(|ctx| {
            ctx.save().expect("save");
            ctx.translate(16.0, 16.0).expect("translate");
            ctx.restore().expect("restore");
            ctx.draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 0, 0, opaque(RED));
        assert_px(&buf, 16, 16, 0);
    }

    #[test]
    fn a_rotated_rect_is_no_longer_upright() {
        let buf = render(|ctx| {
            ctx.translate(16.0, 16.0).expect("translate");
            ctx.rotate(FRAC_PI_4).expect("rotate");
            ctx.draw_rect(Rect::new(-6.0, -6.0, 12.0, 12.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 16, 16, opaque(RED));
        assert_eq!(
            px(&buf, 10, 10) >> 24,
            0,
            "the upright square's corner should now be empty{}",
            dump(&buf)
        );
    }

    #[test]
    fn transforms_compose_innermost_first() {
        let buf = render(|ctx| {
            ctx.translate(8.0, 8.0).expect("translate");
            ctx.scale(2.0, 2.0).expect("scale");
            ctx.draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 8, 8, opaque(RED));
        assert_px(&buf, 15, 15, opaque(RED));
        assert_px(&buf, 7, 7, 0);
        assert_px(&buf, 16, 16, 0);
    }

    #[test]
    fn paths_are_recorded_in_physical_pixels() {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(2.0, 2.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(6.0, 2.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(6.0, 6.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(2.0, 6.0)));
        path.commands.push(PathCommand::Close);

        let buf = render_scaled(2.0, |ctx| {
            ctx.draw_path(&path, &fill(RED)).expect("draw_path");
        });

        assert_px(&buf, 8, 8, opaque(RED));
        assert_eq!(
            px(&buf, 2, 2) >> 24,
            0,
            "logical coords should be empty{}",
            dump(&buf)
        );
    }

    #[test]
    fn interactive_paths_hit_test_in_the_same_space_as_the_click() {
        use crate::cpu::RecordingContext;
        use crate::{DisplayList, InteractionRegistry, InteractiveId};
        use aurea_foundation::AureaResult;

        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(10.0, 10.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(20.0, 10.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(20.0, 20.0)));
        path.commands
            .push(PathCommand::LineTo(Point::new(10.0, 20.0)));
        path.commands.push(PathCommand::Close);

        let mut list = DisplayList::new();
        {
            let mut ctx = RecordingContext::new(&mut list, 64, 64);
            ctx.set_scale_factor(2.0);
            ctx.set_interactive_id(Some(InteractiveId(7)));
            ctx.draw_path(&path, &fill(RED)).expect("draw_path");
        }

        let registry = InteractionRegistry::new();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        registry.register_click(
            InteractiveId(7),
            Arc::new(move |_| -> AureaResult<()> {
                hits_clone.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        registry
            .handle_click(&list, Point::new(30.0, 30.0))
            .expect("handle_click");
        assert_eq!(
            hits.load(Ordering::Relaxed),
            1,
            "click inside the path should hit"
        );

        registry
            .handle_click(&list, Point::new(15.0, 15.0))
            .expect("handle_click");
        assert_eq!(
            hits.load(Ordering::Relaxed),
            1,
            "logical coords are outside the physical path"
        );
    }

    fn stroke(color: Color, width: f32) -> Paint {
        Paint::new()
            .color(color)
            .style(PaintStyle::Stroke)
            .stroke_width(width)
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

    #[test]
    fn text_moves_with_the_transform() {
        let plain = render(|ctx| {
            ctx.draw_text("Hg", Point::new(4.0, 20.0), &fill(RED))
                .expect("draw_text");
        });
        let moved = render(|ctx| {
            ctx.translate(12.0, 0.0).expect("translate");
            ctx.draw_text("Hg", Point::new(4.0, 20.0), &fill(RED))
                .expect("draw_text");
        });

        let leftmost = |b: &[u32]| (0..W).find(|x| (0..H).any(|y| px(b, *x, y) >> 24 != 0));
        let (Some(a), Some(b)) = (leftmost(&plain), leftmost(&moved)) else {
            return;
        };
        assert!(
            b > a,
            "translated text should start further right: {a} then {b}"
        );
    }

    fn rect_path(r: Rect) -> Path {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(r.x, r.y)));
        path.commands
            .push(PathCommand::LineTo(Point::new(r.x + r.width, r.y)));
        path.commands.push(PathCommand::LineTo(Point::new(
            r.x + r.width,
            r.y + r.height,
        )));
        path.commands
            .push(PathCommand::LineTo(Point::new(r.x, r.y + r.height)));
        path.commands.push(PathCommand::Close);
        path
    }

    #[test]
    fn clip_path_with_a_rectangle_clips() {
        let buf = render(|ctx| {
            ctx.clip_path(&rect_path(Rect::new(8.0, 8.0, 8.0, 8.0)))
                .expect("clip_path");
            ctx.draw_rect(Rect::new(0.0, 0.0, 32.0, 32.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 12, 12, opaque(RED));
        assert_px(&buf, 4, 4, 0);
        assert_px(&buf, 20, 20, 0);
    }

    fn triangle() -> Path {
        let mut triangle = Path::new();
        triangle
            .commands
            .push(PathCommand::MoveTo(Point::new(4.0, 4.0)));
        triangle
            .commands
            .push(PathCommand::LineTo(Point::new(28.0, 4.0)));
        triangle
            .commands
            .push(PathCommand::LineTo(Point::new(16.0, 28.0)));
        triangle.commands.push(PathCommand::Close);
        triangle
    }

    #[test]
    fn clip_path_takes_any_shape() {
        let buf = render(|ctx| {
            ctx.clip_path(&triangle()).expect("clip_path");
            ctx.draw_rect(Rect::new(0.0, 0.0, 32.0, 32.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 16, 8, opaque(RED));
        assert_px(&buf, 4, 24, 0);
        assert_px(&buf, 28, 24, 0);
        assert_px(&buf, 16, 30, 0);
        let edge = px(&buf, 10, 16) >> 24;
        assert!(
            edge > 0 && edge < 255,
            "the edge is antialiased{}",
            dump(&buf)
        );
    }

    #[test]
    fn a_rounded_clip_trims_the_corners_and_restore_lifts_it() {
        let round = Path::rounded_rect(Rect::new(0.0, 0.0, 16.0, 16.0), 6.0);
        let buf = render(|ctx| {
            ctx.save().expect("save");
            ctx.clip_path(&round).expect("clip_path");
            ctx.draw_rect(Rect::new(0.0, 0.0, 32.0, 32.0), &fill(RED))
                .expect("draw_rect");
            ctx.restore().expect("restore");
            ctx.draw_rect(Rect::new(24.0, 24.0, 4.0, 4.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 0, 0, 0);
        assert_px(&buf, 8, 8, opaque(RED));
        assert_px(&buf, 20, 8, 0);
        assert_px(&buf, 25, 25, opaque(RED));
    }

    #[test]
    fn a_plain_recording_still_refuses_shaped_clips() {
        use crate::DisplayList;
        use crate::cpu::RecordingContext;

        let mut list = DisplayList::new();
        let mut ctx = RecordingContext::new(&mut list, W, H);
        assert!(ctx.clip_path(&triangle()).is_err());
    }

    #[test]
    fn clip_path_survives_the_transform_that_makes_it_a_rectangle() {
        let buf = render(|ctx| {
            ctx.translate(16.0, 16.0).expect("translate");
            ctx.rotate(FRAC_PI_2).expect("rotate");
            ctx.clip_path(&rect_path(Rect::new(-8.0, -8.0, 16.0, 16.0)))
                .expect("a rotated rectangle is still a rectangle");
            ctx.draw_rect(Rect::new(-32.0, -32.0, 64.0, 64.0), &fill(RED))
                .expect("draw_rect");
        });

        assert_px(&buf, 16, 16, opaque(RED));
        assert_px(&buf, 2, 2, 0);
    }

    #[test]
    fn a_small_change_leaves_the_rest_of_the_frame_intact() {
        let mut r = CpuRasterizer::new(W, H);
        r.init(
            Surface::Cpu,
            SurfaceInfo {
                width: W,
                height: H,
                scale_factor: 1.0,
                pixels: None,
            },
        )
        .expect("init");

        let paint_scene = |ctx: &mut dyn DrawingContext, marker_x: f32| {
            ctx.clear(Color::rgb(20, 20, 20)).expect("clear");
            ctx.draw_rect(Rect::new(2.0, 2.0, 6.0, 6.0), &fill(Color::rgb(0, 200, 0)))
                .expect("static");
            ctx.draw_rect(Rect::new(marker_x, 20.0, 2.0, 5.0), &fill(RED))
                .expect("marker");
        };

        r.set_damage(Some(Rect::new(0.0, 0.0, W as f32, H as f32)));
        {
            let mut ctx = r.begin_frame().expect("begin");
            paint_scene(ctx.as_mut(), 10.0);
        }
        r.end_frame().expect("end");

        {
            let mut ctx = r.begin_frame().expect("begin");
            paint_scene(ctx.as_mut(), 24.0);
        }
        r.end_frame().expect("end");

        let buf: Vec<u32> = r.pixels().to_vec();

        assert_px(&buf, 4, 4, opaque(Color::rgb(0, 200, 0)));
        assert_px(&buf, 24, 22, opaque(RED));
        assert_ne!(
            px(&buf, 10, 22),
            opaque(RED),
            "the old marker should have been painted over{}",
            dump(&buf)
        );
        assert_px(&buf, 28, 28, opaque(Color::rgb(20, 20, 20)));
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
