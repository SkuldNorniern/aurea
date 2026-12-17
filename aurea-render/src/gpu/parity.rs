//! ZenGPU against the CPU renderer on all four channels, split by what is drawn: opaque,
//! degenerate and transparent. Each case skips without a GPU.

use super::zengpu::{ZenGpuContext, ZenGpuRenderer};
use crate::cpu::CpuRasterizer;
use crate::renderer::{DrawingContext, FrameOutcome, Renderer};
use crate::surface::{Surface as RenderSurface, SurfaceInfo};
use crate::types::Image;
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u32_clamped;
use aurea_raster::paint::Paint;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::{GradientStop, LinearGradient, RadialGradient};
use aurea_raster::raster::blend::BlendSpace;
use core::f32::consts::FRAC_PI_2;
use std::sync::Arc;

const W: u32 = 64;
const H: u32 = 48;

/// Both frames, as straight ARGB words, or `None` without a GPU.
fn frames(scale: f32, draw: impl Fn(&mut dyn DrawingContext)) -> Option<(Vec<u32>, Vec<u32>)> {
    frames_in(BlendSpace::default(), scale, draw)
}

/// [`frames`], both mixing in `space`.
fn frames_in(
    space: BlendSpace,
    scale: f32,
    draw: impl Fn(&mut dyn DrawingContext),
) -> Option<(Vec<u32>, Vec<u32>)> {
    let context = ZenGpuContext::new().ok()?;
    let uuid = context.adapter_uuid();
    let adapter = ZenGpuContext::adapters()
        .ok()
        .and_then(|all| all.into_iter().find(|a| a.uuid == uuid))
        .map_or_else(|| "unknown".into(), |a| a.name);
    eprintln!("parity: backend zengpu, adapter {adapter}");
    let mut cpu = CpuRasterizer::new(W, H);
    cpu.set_blend_space(space);
    cpu.init(RenderSurface::Cpu, SurfaceInfo::new(W, H, scale))
        .unwrap();
    draw(&mut *cpu.begin_frame().unwrap());
    cpu.end_frame().unwrap();
    let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), W, H, scale).unwrap();
    gpu.set_blend_space(space);
    draw(&mut *gpu.begin_frame().unwrap());
    assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
    assert!(
        gpu.last_frame_missing().is_empty(),
        "drawn on the gpu, not the cpu"
    );
    let want = cpu.frame_output().expect("cpu").words().to_vec();
    let got = gpu.frame_output().expect("gpu").words().to_vec();
    Some((got, want))
}

/// The largest difference in any of the four channels. Colour under alpha below 8 is not compared: 8-bit
/// premultiplied storage cannot hold it, and it shows at most 3% in a composite.
fn worst(got: &[u32], want: &[u32]) -> u32 {
    got.iter()
        .zip(want)
        .flat_map(|(&g, &w)| {
            let shifts: &[u32] = if g >> 24 < 8 && w >> 24 < 8 {
                &[]
            } else {
                &[0, 8, 16]
            };
            let color = shifts
                .iter()
                .map(move |k| ((g >> k) & 0xFF).abs_diff((w >> k) & 0xFF));
            color.chain([(g >> 24).abs_diff(w >> 24)])
        })
        .max()
        .unwrap_or(0)
}

/// `words` composited over an opaque `base`, as straight alpha over it.
fn over(words: &[u32], base: u8) -> Vec<u32> {
    let mix = |c: u32, a: u32| {
        let (c, b) = (c as f32 / 255.0, f32::from(base) / 255.0);
        let lin = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let l = lin(c) * a as f32 / 255.0 + lin(b) * (1.0 - a as f32 / 255.0);
        let e = if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        f32_to_u32_clamped(e * 255.0 + 0.5)
    };
    words
        .iter()
        .map(|&p| {
            let a = p >> 24;
            0xFF00_0000
                | mix((p >> 16) & 0xFF, a) << 16
                | mix((p >> 8) & 0xFF, a) << 8
                | mix(p & 0xFF, a)
        })
        .collect()
}

fn two_stops() -> Vec<GradientStop> {
    vec![
        GradientStop {
            offset: 0.0,
            color: Color::rgb(220, 70, 10),
        },
        GradientStop {
            offset: 1.0,
            color: Color::rgb(10, 25, 120),
        },
    ]
}

fn radial(radius: f32) -> RadialGradient {
    RadialGradient {
        center: Point::new(32.0, 24.0),
        radius,
        stops: two_stops(),
    }
}

fn linear(end: Point) -> LinearGradient {
    LinearGradient {
        start: Point::new(12.0, 10.0),
        end,
        stops: two_stops(),
    }
}

mod opaque {
    use super::*;

    fn bg(ctx: &mut dyn DrawingContext) {
        ctx.clear(Color::rgb(30, 35, 60)).unwrap();
    }

    #[test]
    fn fractional_gradient_bounds_cover_what_the_cpu_covers() {
        // half-pixel and off-grid edges on every side, leading and trailing
        for rect in [
            Rect::new(10.0, 8.0, 46.1, 20.6),
            Rect::new(10.5, 8.5, 40.0, 20.0),
            Rect::new(9.5, 7.5, 40.5, 20.5),
            Rect::new(10.49, 8.51, 30.02, 20.0),
        ] {
            let Some((got, want)) = frames(1.0, |ctx| {
                bg(ctx);
                ctx.fill_radial_gradient(&radial(14.0), rect).unwrap();
                ctx.fill_linear_gradient(&linear(Point::new(52.0, 36.0)), rect)
                    .unwrap();
            }) else {
                return;
            };
            assert!(worst(&got, &want) <= 2, "{rect:?}: {}", worst(&got, &want));
        }
    }

    #[test]
    fn fractional_scale_gradient_matches() {
        for scale in [1.25, 1.5] {
            let Some((got, want)) = frames(scale, |ctx| {
                bg(ctx);
                ctx.fill_radial_gradient(&radial(10.0), Rect::new(6.0, 4.0, 30.1, 14.6))
                    .unwrap();
            }) else {
                return;
            };
            assert!(
                worst(&got, &want) <= 2,
                "scale {scale}: {}",
                worst(&got, &want)
            );
        }
    }

    #[test]
    fn rotated_and_clipped_gradients_match() {
        let Some((got, want)) = frames(1.0, |ctx| {
            bg(ctx);
            ctx.save().unwrap();
            ctx.translate(32.0, 24.0).unwrap();
            ctx.rotate(FRAC_PI_2).unwrap();
            ctx.translate(-32.0, -24.0).unwrap();
            ctx.fill_radial_gradient(&radial(14.0), Rect::new(10.0, 8.0, 40.1, 20.6))
                .unwrap();
            ctx.restore().unwrap();
            ctx.save().unwrap();
            ctx.clip_rect(Rect::new(20.0, 30.0, 30.0, 10.0)).unwrap();
            ctx.fill_linear_gradient(
                &linear(Point::new(52.0, 36.0)),
                Rect::new(14.5, 28.5, 40.2, 14.3),
            )
            .unwrap();
            ctx.restore().unwrap();
        }) else {
            return;
        };
        assert!(worst(&got, &want) <= 2, "{}", worst(&got, &want));
    }
}

mod degenerate {
    use super::*;

    fn unchanged(draw: impl Fn(&mut dyn DrawingContext)) {
        let Some((got, want)) = frames(1.0, |ctx| {
            ctx.clear(Color::rgb(30, 35, 60)).unwrap();
            draw(ctx);
        }) else {
            return;
        };
        assert!(
            want.iter().all(|&p| p == 0xFF1E_233C),
            "cpu left background"
        );
        assert_eq!(worst(&got, &want), 0);
    }

    const FILL: Rect = Rect {
        x: 10.0,
        y: 8.0,
        width: 40.0,
        height: 25.0,
    };

    #[test]
    fn zero_length_linear_paints_nothing() {
        let same = Point::new(12.0, 10.0);
        unchanged(|ctx| ctx.fill_linear_gradient(&linear(same), FILL).unwrap());
    }

    #[test]
    fn zero_and_negative_radius_paint_nothing() {
        for r in [0.0, -3.0] {
            unchanged(|ctx| ctx.fill_radial_gradient(&radial(r), FILL).unwrap());
        }
    }

    #[test]
    fn a_collapsing_transform_paints_nothing() {
        unchanged(|ctx| {
            ctx.scale(0.0, 1.0).unwrap();
            ctx.fill_linear_gradient(&linear(Point::new(52.0, 36.0)), FILL)
                .unwrap();
        });
    }

    #[test]
    fn near_degenerate_gradients_still_render() {
        let Some((got, want)) = frames(1.0, |ctx| {
            ctx.clear(Color::rgb(30, 35, 60)).unwrap();
            ctx.fill_linear_gradient(&linear(Point::new(12.0, 11.0)), FILL)
                .unwrap();
            ctx.fill_radial_gradient(&radial(1.0), Rect::new(24.0, 16.0, 16.0, 16.0))
                .unwrap();
        }) else {
            return;
        };
        assert!(want.iter().any(|&p| p != 0xFF1E_233C), "cpu painted");
        assert!(worst(&got, &want) <= 2, "{}", worst(&got, &want));
    }
}

mod transparent {
    use super::*;

    fn scene(clear: Color) -> impl Fn(&mut dyn DrawingContext) {
        move |ctx| {
            ctx.clear(clear).unwrap();
            let layer = |r, g, b, a| Paint::new().color(Color::rgba(r, g, b, a));
            ctx.draw_rect(Rect::new(8.0, 8.0, 30.0, 24.0), &layer(20, 200, 40, 128))
                .unwrap();
            ctx.draw_rect(Rect::new(24.0, 16.0, 30.0, 24.0), &layer(220, 30, 30, 128))
                .unwrap();
            ctx.draw_circle(Point::new(48.0, 12.0), 6.0, &layer(30, 30, 230, 90))
                .unwrap();
        }
    }

    /// Levels left where 8-bit premultiplied storage rounds.
    const TOLERANCE: u32 = 6;

    #[test]
    fn a_transparent_clear_keeps_its_alpha() {
        for clear in [
            Color::rgba(180, 60, 20, 0),
            Color::rgba(180, 60, 20, 100),
            Color::rgba(0, 0, 0, 0),
        ] {
            let Some((got, want)) = frames(1.0, scene(clear)) else {
                return;
            };
            assert!(
                worst(&got, &want) <= TOLERANCE,
                "{clear:?}: {}",
                worst(&got, &want)
            );
        }
    }

    #[test]
    fn translucent_layers_composite_like_the_cpu() {
        let Some((got, want)) = frames(1.0, scene(Color::rgba(180, 60, 20, 0))) else {
            return;
        };
        for base in [0, 255] {
            let d = worst(&over(&got, base), &over(&want, base));
            assert!(d <= 3, "over {base}: {d}");
        }
    }

    #[test]
    fn an_image_over_a_transparent_clear_matches() {
        let image = Image::new(
            2,
            2,
            [
                [255, 0, 0, 255],
                [0, 0, 255, 128],
                [0, 255, 0, 64],
                [255, 255, 0, 255],
            ]
            .concat(),
        );
        let Some((got, want)) = frames(1.0, |ctx| {
            ctx.clear(Color::rgba(180, 60, 20, 0)).unwrap();
            ctx.draw_image_rect(&image, Rect::new(6.0, 6.0, 20.0, 20.0))
                .unwrap();
        }) else {
            return;
        };
        for base in [0, 255] {
            let d = worst(&over(&got, base), &over(&want, base));
            assert!(d <= 3, "over {base}: {d}");
        }
    }

    #[test]
    fn an_opaque_clear_is_exact() {
        let Some((got, want)) = frames(1.0, scene(Color::rgb(30, 35, 60))) else {
            return;
        };
        assert!(worst(&got, &want) <= 2, "{}", worst(&got, &want));
    }
}

mod srgb_space {
    use super::*;

    #[test]
    fn translucent_shapes_gradients_and_images_mix_as_the_cpu_does() {
        let image = Image::new(
            2,
            2,
            [
                [255, 0, 0, 255],
                [0, 0, 255, 128],
                [0, 255, 0, 64],
                [255, 255, 0, 255],
            ]
            .concat(),
        );
        for space in [BlendSpace::Srgb, BlendSpace::Linear] {
            let Some((got, want)) = frames_in(space, 1.0, |ctx| {
                ctx.clear(Color::rgb(30, 35, 60)).unwrap();
                let layer = |r, g, b, a| Paint::new().color(Color::rgba(r, g, b, a));
                ctx.draw_rect(Rect::new(8.0, 8.0, 30.0, 24.0), &layer(20, 200, 40, 128))
                    .unwrap();
                ctx.draw_circle(Point::new(48.0, 12.0), 6.0, &layer(30, 30, 230, 90))
                    .unwrap();
                ctx.fill_linear_gradient(
                    &linear(Point::new(52.0, 36.0)),
                    Rect::new(4.0, 30.0, 40.0, 14.0),
                )
                .unwrap();
                ctx.draw_image_rect(&image, Rect::new(44.0, 26.0, 16.0, 16.0))
                    .unwrap();
                ctx.draw_text("ab", Point::new(6.0, 24.0), &layer(255, 240, 200, 200))
                    .unwrap();
            }) else {
                return;
            };
            assert!(worst(&got, &want) <= 4, "{space:?}: {}", worst(&got, &want));
        }
    }
}
