//! Draw columns match one path of the same bars, at any scale and under a clip.

use aurea_render::{Color, CpuRasterizer, DrawingContext, Paint, Path, PathCommand, Point, Rect};

fn spans() -> Vec<(f32, f32)> {
    (0..40)
        .map(|i| {
            let i = i as f32;
            (20.0 - (i * 0.7).sin() * 12.0, 22.0 + (i * 0.4).cos() * 14.0)
        })
        .collect()
}

#[test]
fn columns_match_a_path_of_their_bars_at_any_scale_and_with_a_clip() {
    let color = Color::rgba(200, 180, 60, 200);
    for scale in [1.0, 1.5, 2.0] {
        let drawn = |use_columns: bool| {
            CpuRasterizer::offscreen((70, 50), scale, |ctx: &mut dyn DrawingContext| {
                ctx.clear(Color::rgb(20, 30, 40))?;
                ctx.clip_rect(Rect::new(10.0, 4.0, 40.0, 40.0))?;
                if use_columns {
                    return ctx.draw_columns(3.5, 1.5, &spans(), color);
                }
                let mut bars = Path::new();
                for (i, &(a, b)) in spans().iter().enumerate() {
                    let left = 3.5 + i as f32 * 1.5;
                    let (right, top, bottom) = (left + 1.5, a.min(b), a.max(b));
                    bars.commands.extend([
                        PathCommand::MoveTo(Point::new(left, top)),
                        PathCommand::LineTo(Point::new(right, top)),
                        PathCommand::LineTo(Point::new(right, bottom)),
                        PathCommand::LineTo(Point::new(left, bottom)),
                        PathCommand::Close,
                    ]);
                }
                ctx.draw_path(&bars, &Paint::new().color(color))
            })
            .expect("draw")
        };
        let (columns, path) = (drawn(true), drawn(false));
        let worst = columns
            .rgba
            .iter()
            .zip(&path.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(worst <= Some(1), "{worst:?} at {scale}");
        let pixels = columns.rgba.as_chunks::<4>().0;
        assert!(pixels.iter().any(|p| *p != pixels[0]));
    }
}
