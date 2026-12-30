//! ZenGPU against the CPU renderer on all four channels, split by what is drawn: opaque,
//! degenerate and transparent. Each case skips without a GPU, and on a software
//! one, which rounds its own way.

use super::zengpu::{ZenGpuContext, ZenGpuRenderer};
use crate::cpu::CpuRasterizer;
use crate::effect::Effect;
use crate::renderer::{DrawingContext, FrameOutcome, Renderer};
use crate::surface::{Surface as RenderSurface, SurfaceInfo};
use crate::types::{Image, Transform};
use crate::yuv::YuvImage;
use aurea_raster::geometry::path::{Path, PathCommand};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u32_clamped;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::paint::brush::Brush;
use aurea_raster::paint::color::Color;
use aurea_raster::paint::gradient::{
    ConicGradient, GradientSpread, GradientStop, LinearGradient, RadialGradient,
};
use aurea_raster::raster::blend::BlendSpace;
use core::f32::consts::FRAC_PI_2;
use std::sync::{Arc, Mutex, PoisonError};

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
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    // llvmpipe crashed with several contexts opening at once
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let context = ZenGpuContext::new().ok()?;
    let info = context.info();
    eprintln!("parity: backend zengpu, adapter {}", info.name);
    if info.software {
        return None;
    }
    let mut cpu = CpuRasterizer::with_size((W, H));
    cpu.set_blend_space(space);
    cpu.init(RenderSurface::Cpu, SurfaceInfo::with_size((W, H), scale))
        .unwrap();
    draw(&mut *cpu.begin_frame().unwrap());
    cpu.end_frame().unwrap();
    let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (W, H), scale).unwrap();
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

fn two_stops() -> [GradientStop; 2] {
    [
        GradientStop::new(0.0, Color::rgb(220, 70, 10)),
        GradientStop::new(1.0, Color::rgb(10, 25, 120)),
    ]
}

fn radial(radius: f32) -> RadialGradient {
    RadialGradient::new(Point::new(32.0, 24.0), radius).with_stops(&two_stops())
}

fn linear(end: Point) -> LinearGradient {
    LinearGradient::new(Point::new(12.0, 10.0), end).with_stops(&two_stops())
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
                ctx.draw_rect(rect, &Paint::new().brush(radial(14.0)))
                    .unwrap();
                ctx.draw_rect(rect, &Paint::new().brush(linear(Point::new(52.0, 36.0))))
                    .unwrap();
            }) else {
                return;
            };
            assert!(worst(&got, &want) <= 2, "{rect:?}: {}", worst(&got, &want));
        }
    }

    #[test]
    fn an_infinite_radius_makes_a_pill() {
        let pill = |radius: f32| {
            frames(1.0, |ctx| {
                bg(ctx);
                let paint = Paint::new().color(Color::rgb(200, 90, 40));
                ctx.draw_round_rect(Rect::new(8.0, 8.0, 40.0, 20.0), radius, &paint)
                    .unwrap();
            })
        };
        assert!(pill(f32::INFINITY) == pill(10.0));
    }

    #[test]
    fn a_path_far_past_the_frame_shows_where_it_crosses() {
        let Some((got, want)) = frames(1.0, |ctx| {
            bg(ctx);
            let mut line = Path::new();
            line.commands.extend([
                PathCommand::MoveTo(Point::new(-60_000.0, -50_000.0)),
                PathCommand::LineTo(Point::new(60_000.0, 50_040.0)),
            ]);
            let stroke = Paint::new()
                .color(Color::rgb(200, 90, 40))
                .style(PaintStyle::Stroke)
                .stroke_width(6.0);
            ctx.draw_path(&line, &stroke).unwrap();
        }) else {
            return;
        };
        assert!(want.contains(&0xFFC8_5A28), "it crosses");
        let d = worst(&got, &want);
        assert!(d <= 12, "differ by {d} of 255");
    }

    #[test]
    fn fractional_scale_gradient_matches() {
        for scale in [1.25, 1.5] {
            let Some((got, want)) = frames(scale, |ctx| {
                bg(ctx);
                ctx.draw_rect(
                    Rect::new(6.0, 4.0, 30.1, 14.6),
                    &Paint::new().brush(radial(10.0)),
                )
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
    fn every_brush_matches_on_shapes_strokes_and_text() {
        let middle = Point::new(32.0, 24.0);
        let turn = Transform::rotate(0.4);
        let brushes = [
            Brush::from(linear(Point::new(30.0, 16.0)).spread(GradientSpread::Reflect)),
            Brush::from(radial(9.0).transform(turn).spread(GradientSpread::Repeat)),
            Brush::from(radial(20.0).start_circle(Point::new(26.0, 18.0), 3.0)),
            Brush::from(radial(4.0).start_circle(Point::new(12.0, 24.0), 9.0)),
            Brush::from(ConicGradient::new(middle, 0.6).with_stops(&two_stops())),
        ];
        for brush in brushes {
            let paint = Paint::new().brush(brush.clone());
            let line = paint.clone().style(PaintStyle::Stroke).stroke_width(5.0);
            let Some((got, want)) = frames(1.0, |ctx| {
                bg(ctx);
                ctx.draw_round_rect(Rect::new(3.5, 3.0, 40.0, 30.0), 9.0, &paint)
                    .unwrap();
                ctx.set_alpha(0.6).unwrap();
                ctx.draw_circle(middle, 18.0, &line).unwrap();
                ctx.draw_text("ab", Point::new(38.0, 40.0), &paint).unwrap();
            }) else {
                return;
            };
            // an edge between two colours may fall on either side of a pixel
            let off = got
                .iter()
                .zip(&want)
                .filter(|(a, b)| worst(&[**a], &[**b]) > 2);
            assert!(off.count() <= 4, "{brush:?}: {}", worst(&got, &want));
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
            ctx.draw_rect(
                Rect::new(10.0, 8.0, 40.1, 20.6),
                &Paint::new().brush(radial(14.0)),
            )
            .unwrap();
            ctx.restore().unwrap();
            ctx.save().unwrap();
            ctx.clip_rect(Rect::new(20.0, 30.0, 30.0, 10.0)).unwrap();
            ctx.draw_rect(
                Rect::new(14.5, 28.5, 40.2, 14.3),
                &Paint::new().brush(linear(Point::new(52.0, 36.0))),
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
        unchanged(|ctx| {
            ctx.draw_rect(FILL, &Paint::new().brush(linear(same)))
                .unwrap()
        });
    }

    #[test]
    fn zero_and_negative_radius_paint_nothing() {
        for r in [0.0, -3.0] {
            unchanged(|ctx| ctx.draw_rect(FILL, &Paint::new().brush(radial(r))).unwrap());
        }
    }

    #[test]
    fn a_collapsing_transform_paints_nothing() {
        unchanged(|ctx| {
            ctx.scale(0.0, 1.0).unwrap();
            ctx.draw_rect(FILL, &Paint::new().brush(linear(Point::new(52.0, 36.0))))
                .unwrap();
        });
    }

    #[test]
    fn near_degenerate_gradients_still_render() {
        let Some((got, want)) = frames(1.0, |ctx| {
            ctx.clear(Color::rgb(30, 35, 60)).unwrap();
            ctx.draw_rect(FILL, &Paint::new().brush(linear(Point::new(12.0, 11.0))))
                .unwrap();
            ctx.draw_rect(
                Rect::new(24.0, 16.0, 16.0, 16.0),
                &Paint::new().brush(radial(1.0)),
            )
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
    fn frost_and_blend_modes_mix_with_a_translucent_frame_as_the_cpu_does() {
        let draw = |ctx: &mut dyn DrawingContext| {
            ctx.clear(Color::rgba(40, 90, 160, 120)).unwrap();
            let red = Paint::new().color(Color::rgb(210, 60, 40));
            ctx.draw_rect(Rect::new(8.0, 0.0, 10.0, 48.0), &red)
                .unwrap();
            let glass = Path::rounded_rect(Rect::new(4.0, 4.0, 40.0, 24.0), 6.0);
            let tint = Effect::Tint(Color::rgba(255, 255, 255, 60));
            ctx.backdrop(&glass, &[Effect::Blur(6.0), tint]).unwrap();
            ctx.set_blend_mode(BlendMode::Multiply).unwrap();
            ctx.draw_rect(Rect::new(12.0, 20.0, 44.0, 20.0), &red)
                .unwrap();
        };
        let Some((got, want)) = frames(1.0, draw) else {
            return;
        };
        let d = worst(&got, &want);
        assert!(d <= 12, "differ by {d} of 255");
    }

    #[test]
    fn a_frame_drawn_on_the_cpu_replaces_the_last_one() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (W, H), 1.0).unwrap();
        // a translucent clear under a clip is the CPU's
        let mut frame = |shade: u8| {
            let mut ctx = gpu.begin_frame().unwrap();
            ctx.clear(Color::rgb(shade, 0, 0)).unwrap();
            ctx.clip_rect(Rect::new(0.0, 0.0, 20.0, 20.0)).unwrap();
            ctx.clear(Color::rgba(0, 0, 200, 100)).unwrap();
            drop(ctx);
            gpu.end_frame().unwrap();
            let shown = gpu.frame_output().expect("gpu").words();
            (shown[0], shown[(W * H - 1) as usize])
        };
        frame(10);
        let (inside, outside) = frame(200);
        assert_eq!(inside >> 24, 100);
        assert_eq!(outside, 0xFFC8_0000);
    }

    #[test]
    fn an_image_over_a_transparent_clear_matches() {
        let image = Image::new(
            (2, 2),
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
            (2, 2),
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
                ctx.draw_rect(
                    Rect::new(4.0, 30.0, 40.0, 14.0),
                    &Paint::new().brush(linear(Point::new(52.0, 36.0))),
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

mod yuv {
    use super::*;
    use aurea_media::mp4::Reader;
    use aurea_media::{Codec, Track};
    use aurea_video::{Decoder, YuvColors, YuvMatrix, YuvTransfer};

    /// A picture of odd sides whose colours change slowly, `shift` samples along.
    fn picture((width, height): (u32, u32), shift: u32) -> YuvImage {
        let plane = |width: u32, height: u32, step: u32, base: u32| {
            let at = |i: u32| base + (i % width) * step + (i / width) * 2 + shift;
            let bytes = (0..width * height).map(|i| u8::try_from(at(i)).expect("a byte"));
            bytes.collect::<Vec<u8>>()
        };
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let planes = [
            plane(width, height, 1, 60),
            plane(cw, ch, 1, 70),
            plane(cw, ch, 0, 90),
        ];
        let image = YuvImage::from_planes((width, height), planes, (width as usize, cw as usize));
        image.expect("planes of its size")
    }

    #[test]
    fn a_yuv_picture_matches_the_cpu_at_its_size_enlarged_shrunk_and_turned() {
        let image = picture((33, 21), 0);
        for space in [BlendSpace::Srgb, BlendSpace::Linear] {
            let Some((got, want)) = frames_in(space, 1.0, |ctx| {
                ctx.clear(Color::rgb(30, 35, 60)).unwrap();
                ctx.draw_yuv(&image, Rect::new(0.0, 0.0, 33.0, 21.0))
                    .unwrap();
                ctx.draw_yuv(&image, Rect::new(34.0, 0.0, 30.0, 40.0))
                    .unwrap();
                ctx.draw_yuv(&image, Rect::new(0.0, 22.0, 16.5, 10.5))
                    .unwrap();
                ctx.transform(Transform::rotate(0.3)).unwrap();
                ctx.draw_yuv(&image, Rect::new(28.3, 24.2, 20.0, 12.0))
                    .unwrap();
            }) else {
                return;
            };
            assert!(worst(&got, &want) <= 3, "{space:?}: {}", worst(&got, &want));
        }
        assert!(image.is_drawn_as_image(), "by the cpu renderer");
    }

    #[test]
    fn the_colours_of_other_standards_match_the_cpu() {
        for matrix in [YuvMatrix::Bt709, YuvMatrix::Bt2020] {
            for full_range in [false, true] {
                let colors = YuvColors::new(matrix, full_range);
                let image = picture((32, 20), 30).with_colors(colors);
                let Some((got, want)) = frames(1.0, |ctx| {
                    ctx.draw_yuv(&image, Rect::new(0.0, 0.0, 32.0, 20.0))
                        .unwrap();
                }) else {
                    return;
                };
                assert!(worst(&got, &want) <= 3, "{colors:?}");
            }
        }
    }

    #[test]
    fn ten_bits_and_hdr_match_the_cpu() {
        let plane = |width: u16, height: u16, step: u16, base: u16| {
            let rows = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
            let samples = rows.map(|(x, y)| (base + x * step + y * 5) << 6);
            samples.flat_map(u16::to_le_bytes).collect::<Vec<u8>>()
        };
        let planes = || {
            [
                plane(32, 20, 22, 90),
                plane(16, 10, 9, 420),
                plane(16, 10, 5, 440),
            ]
        };
        for transfer in [YuvTransfer::Sdr, YuvTransfer::Pq, YuvTransfer::Hlg] {
            for full_range in [false, true] {
                let colors = YuvColors::new(YuvMatrix::Bt2020, full_range).transfer(transfer);
                let image = YuvImage::from_deep_planes((32, 20), planes(), (64, 32)).unwrap();
                let image = image.with_colors(colors);
                let Some((got, want)) = frames(1.0, |ctx| {
                    ctx.draw_yuv(&image, Rect::new(0.0, 0.0, 32.0, 20.0))
                        .unwrap();
                }) else {
                    return;
                };
                assert!(
                    worst(&got, &want) <= 3,
                    "{colors:?}: {}",
                    worst(&got, &want)
                );
            }
        }
    }

    /// The first pictures of a clip decoded on `context`, or `None` when its GPU decodes no video.
    fn decoded(context: &Arc<ZenGpuContext>, count: usize) -> Option<Vec<YuvImage>> {
        const CLIP: &[u8] = include_bytes!("../../../aurea-video/tests/clip.mp4");
        let mut reader = Reader::new(CLIP, Track::Video).expect("a clip");
        let Codec::H264(config) = reader.codec().clone() else {
            return None;
        };
        let sets: Vec<&[u8]> = config.sets().iter().map(Vec::as_slice).collect();
        let mut decoder = Decoder::h264(1 << 20, &sets).on_gpu(context.clone());
        let mut packet = Vec::new();
        let mut picture = || {
            reader.next_packet(&mut packet).expect("read");
            let units: Vec<_> = config.units(&packet).collect();
            let picture = decoder.decode(&units).ok()??;
            assert!(decoder.is_on_gpu());
            YuvImage::try_from(picture).ok()
        };
        (0..count).map(|_| picture()).collect()
    }

    #[test]
    fn a_picture_the_gpu_decoded_is_drawn_from_there_and_as_the_cpu_does() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let Some(pictures) = decoded(&context, 4) else {
            return;
        };
        let last = pictures.last().expect("a picture");
        assert_eq!((last.size().width, last.size().height), (160, 120));
        let rect = Rect::new(0.0, 0.0, 160.0, 120.0);

        let mut cpu = CpuRasterizer::with_size((W, H));
        let surface = SurfaceInfo::with_size((W, H), 1.0);
        cpu.init(RenderSurface::Cpu, surface).unwrap();
        cpu.begin_frame().unwrap().draw_yuv(last, rect).unwrap();
        cpu.end_frame().unwrap();
        let want = cpu.frame_output().expect("cpu").words().to_vec();

        // where it was decoded, and a device it has to be sent to
        let other = Arc::new(ZenGpuContext::new().expect("opened before"));
        for (context, textures) in [(context, 0), (other, 1)] {
            let mut gpu = ZenGpuRenderer::offscreen(context, (W, H), 1.0).unwrap();
            gpu.begin_frame().unwrap().draw_yuv(last, rect).unwrap();
            assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
            assert_eq!(gpu.backend().device_textures(), textures);
            let got = gpu.frame_output().expect("gpu").words().to_vec();
            assert!(worst(&got, &want) <= 3, "{}", worst(&got, &want));
        }
    }

    #[test]
    fn a_playing_video_keeps_one_texture_and_is_not_converted() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (W, H), 1.0).unwrap();
        let mut shown = Vec::new();
        for shift in [0, 40, 80] {
            let image = picture((32, 20), shift);
            let mut ctx = gpu.begin_frame().unwrap();
            ctx.draw_yuv(&image, Rect::new(0.0, 0.0, 32.0, 20.0))
                .unwrap();
            drop(ctx);
            assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
            assert_eq!(gpu.backend().device_textures(), 1);
            assert!(!image.is_drawn_as_image());
            shown.push(gpu.frame_output().expect("gpu").words()[0]);
        }
        assert!(shown[0] != shown[1] && shown[1] != shown[2]);
        drop(gpu.begin_frame().unwrap());
        gpu.end_frame().unwrap();
        assert_eq!(gpu.backend().device_textures(), 0);
    }
}
