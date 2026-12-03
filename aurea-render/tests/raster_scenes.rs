//! Pins the CPU rasterizer's output for a fixed set of scenes. Each hash covers every pixel of
//! the frame, so any change to a primitive's arithmetic or blending shows up here.

use aurea_raster::raster::blend::BlendSpace;
use aurea_render::{
    BlendMode, Color, CpuRasterizer, DrawingContext, FillRule, GradientStop, Image, LineCap,
    LineJoin, LinearGradient, Paint, PaintStyle, Path, PathCommand, Point, RadialGradient, Rect,
    Renderer, Sampling, Surface, SurfaceInfo, Transform,
};

use std::f32::consts::{FRAC_PI_2, PI};

const W: u32 = 128;
const H: u32 = 96;

type Scene = fn(&mut dyn DrawingContext);

fn render(space: BlendSpace, scene: Scene) -> Vec<u32> {
    let mut r = CpuRasterizer::new(W, H);
    r.set_blend_space(space);
    let info = SurfaceInfo {
        width: W,
        height: H,
        scale_factor: 1.0,
        pixels: None,
    };
    r.init(Surface::Cpu, info).expect("init");
    {
        let mut ctx = r.begin_frame().expect("begin_frame");
        scene(ctx.as_mut());
    }
    r.end_frame().expect("end_frame");
    r.pixels().to_vec()
}

fn fnv1a(pixels: &[u32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in pixels {
        for b in p.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

fn backdrop(ctx: &mut dyn DrawingContext) {
    let paint = Paint::new().color(Color::rgb(70, 110, 180));
    ctx.draw_rect(Rect::new(0.0, 0.0, W as f32, H as f32), &paint)
        .expect("backdrop");
}

fn fill_rects(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    for i in 0..12u8 {
        let f = f32::from(i);
        let paint = Paint::new().color(Color::rgba(200, 40u8.wrapping_mul(i), 90, 60 + i * 15));
        ctx.draw_rect(
            Rect::new(3.5 + f * 9.25, 2.25 + f * 6.5, 17.75, 11.5),
            &paint,
        )
        .expect("rect");
    }
    ctx.clip_rect(Rect::new(20.5, 20.5, 60.0, 40.0))
        .expect("clip");
    ctx.draw_rect(
        Rect::new(0.0, 0.0, W as f32, H as f32),
        &Paint::new().color(Color::rgba(255, 255, 0, 128)),
    )
    .expect("clipped rect");
}

fn round_rects(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    for i in 0..6u8 {
        let f = f32::from(i);
        let paint = Paint::new().color(Color::rgba(250, 230, 120, 200));
        ctx.draw_round_rect(
            Rect::new(4.5 + f * 20.0, 8.25 + f * 9.0, 30.5, 22.0),
            4.0 + f * 3.0,
            &paint,
        )
        .expect("round rect");
    }
    ctx.draw_round_rect(
        Rect::new(10.0, 60.0, 100.0, 30.0),
        40.0,
        &Paint::new().color(Color::rgb(20, 20, 20)),
    )
    .expect("pill");
}

fn shadows(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    ctx.draw_shadow(
        Rect::new(20.0, 20.0, 50.0, 30.0),
        8.0,
        12.0,
        Color::rgba(0, 0, 0, 160),
    )
    .expect("shadow");
    ctx.draw_shadow(
        Rect::new(70.0, 50.0, 40.0, 25.0),
        0.0,
        6.0,
        Color::rgba(10, 10, 60, 120),
    )
    .expect("shadow");
}

fn circles(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    for i in 0..5u8 {
        let f = f32::from(i);
        let paint = Paint::new().color(Color::rgba(255, 120, 40, 180 + i * 10));
        ctx.draw_circle(Point::new(20.0 + f * 22.5, 40.5), 9.0 + f * 2.5, &paint)
            .expect("circle");
    }
    ctx.draw_circle(
        Point::new(64.25, 80.0),
        30.0,
        &Paint::new()
            .color(Color::rgb(30, 220, 90))
            .style(PaintStyle::Stroke)
            .stroke_width(3.0),
    )
    .expect("ring");
}

fn star(center: Point, outer: f32, inner: f32) -> Path {
    let mut commands = Vec::new();
    for i in 0..10u8 {
        let r = if i % 2 == 0 { outer } else { inner };
        let a = f32::from(i) * PI / 5.0 - FRAC_PI_2;
        let p = Point::new(center.x + r * a.cos(), center.y + r * a.sin());
        commands.push(if i == 0 {
            PathCommand::MoveTo(p)
        } else {
            PathCommand::LineTo(p)
        });
    }
    commands.push(PathCommand::Close);
    Path {
        commands,
        fill_rule: FillRule::NonZero,
    }
}

fn curves(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    let mut even_odd = star(Point::new(30.0, 45.0), 26.0, 11.0);
    even_odd.fill_rule = FillRule::EvenOdd;
    ctx.draw_path(&even_odd, &Paint::new().color(Color::rgb(240, 240, 240)))
        .expect("even-odd star");
    ctx.draw_path(
        &star(Point::new(90.0, 45.0), 30.0, 12.0),
        &Paint::new().color(Color::rgba(200, 60, 200, 210)),
    )
    .expect("star");
    let bezier = Path {
        commands: vec![
            PathCommand::MoveTo(Point::new(5.0, 90.0)),
            PathCommand::CubicTo(
                Point::new(30.0, 60.0),
                Point::new(60.0, 95.0),
                Point::new(80.0, 70.0),
            ),
            PathCommand::QuadTo(Point::new(100.0, 50.0), Point::new(125.0, 88.0)),
            PathCommand::LineTo(Point::new(125.0, 94.0)),
            PathCommand::LineTo(Point::new(5.0, 94.0)),
            PathCommand::Close,
        ],
        fill_rule: FillRule::NonZero,
    };
    ctx.draw_path(&bezier, &Paint::new().color(Color::rgb(90, 200, 230)))
        .expect("bezier");
}

fn strokes(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    let caps = [LineCap::Butt, LineCap::Round, LineCap::Square];
    let joins = [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel];
    for (i, cap) in caps.iter().enumerate() {
        let y = 10.0 + i as f32 * 12.0;
        let paint = Paint::new()
            .color(Color::rgb(255, 255, 255))
            .style(PaintStyle::Stroke)
            .stroke_width(5.0)
            .line_cap(*cap);
        ctx.draw_line(8.0, y, 60.0, y + 4.0, &paint).expect("line");
    }
    for (i, join) in joins.iter().enumerate() {
        let x = 70.0 + i as f32 * 18.0;
        let path = Path {
            commands: vec![
                PathCommand::MoveTo(Point::new(x, 10.0)),
                PathCommand::LineTo(Point::new(x + 12.0, 40.0)),
                PathCommand::LineTo(Point::new(x + 24.0, 10.0)),
            ],
            fill_rule: FillRule::NonZero,
        };
        let paint = Paint::new()
            .color(Color::rgb(255, 210, 40))
            .style(PaintStyle::Stroke)
            .stroke_width(6.0)
            .line_join(*join)
            .miter_limit(3.0);
        ctx.draw_path(&path, &paint).expect("join");
    }
    let dashed = Paint::new()
        .color(Color::rgb(120, 255, 160))
        .style(PaintStyle::Stroke)
        .stroke_width(3.0)
        .dash(&[9.0, 4.0], 2.0);
    ctx.draw_path(&star(Point::new(30.0, 72.0), 20.0, 9.0), &dashed)
        .expect("dashed star");
    let ring = Path {
        commands: vec![
            PathCommand::MoveTo(Point::new(90.0, 60.0)),
            PathCommand::CubicTo(
                Point::new(125.0, 55.0),
                Point::new(125.0, 92.0),
                Point::new(95.0, 90.0),
            ),
        ],
        fill_rule: FillRule::NonZero,
    };
    ctx.draw_path(
        &ring,
        &Paint::new()
            .color(Color::rgb(255, 90, 90))
            .style(PaintStyle::Stroke)
            .stroke_width(7.5)
            .line_cap(LineCap::Round),
    )
    .expect("curve stroke");
}

fn stops() -> Vec<GradientStop> {
    vec![
        GradientStop {
            offset: 0.0,
            color: Color::rgb(255, 0, 0),
        },
        GradientStop {
            offset: 0.5,
            color: Color::rgba(0, 255, 0, 160),
        },
        GradientStop {
            offset: 1.0,
            color: Color::rgb(0, 0, 255),
        },
    ]
}

fn gradients(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    let linear = LinearGradient {
        start: Point::new(4.0, 4.0),
        end: Point::new(120.0, 30.0),
        stops: stops(),
    };
    ctx.fill_linear_gradient(&linear, Rect::new(4.0, 4.0, 116.0, 26.0))
        .expect("linear");
    let radial = RadialGradient {
        center: Point::new(40.0, 65.0),
        radius: 28.0,
        stops: stops(),
    };
    ctx.fill_radial_gradient(&radial, Rect::new(0.0, 36.0, 80.0, 60.0))
        .expect("radial");
    let blob = star(Point::new(100.0, 70.0), 24.0, 14.0);
    ctx.fill_path_linear_gradient(&blob, &linear)
        .expect("path linear");
    ctx.fill_path_radial_gradient(&star(Point::new(40.0, 70.0), 8.0, 4.0), &radial)
        .expect("path radial");
}

fn blend_modes(ctx: &mut dyn DrawingContext) {
    let modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
    ];
    let gradient = LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(W as f32, 0.0),
        stops: stops(),
    };
    ctx.fill_linear_gradient(&gradient, Rect::new(0.0, 0.0, W as f32, H as f32))
        .expect("base");
    for (i, mode) in modes.iter().enumerate() {
        let i = i as f32;
        ctx.set_blend_mode(*mode).expect("mode");
        ctx.draw_rect(
            Rect::new(
                4.0 + (i % 4.0) * 30.0,
                4.0 + (i / 4.0).floor() * 30.0,
                26.0,
                26.0,
            ),
            &Paint::new().color(Color::rgba(180, 90, 230, 170)),
        )
        .expect("blend rect");
        ctx.draw_round_rect(
            Rect::new(
                10.0 + (i % 4.0) * 30.0,
                10.0 + (i / 4.0).floor() * 30.0,
                14.0,
                14.0,
            ),
            5.0,
            &Paint::new().color(Color::rgb(250, 200, 30)),
        )
        .expect("blend round");
    }
    ctx.set_blend_mode(BlendMode::Normal).expect("reset");
}

fn channel(i: u32, size: u32) -> u8 {
    u8::try_from(i * 255 / size).expect("channel")
}

fn checker(size: u32) -> Image {
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let on = (x / 2 + y / 2) % 2 == 0;
            let v = if on { 240 } else { 30 };
            data.extend_from_slice(&[v, channel(x, size), channel(y, size), 230]);
        }
    }
    Image::new(size, size, data)
}

fn images(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    let image = checker(16);
    ctx.set_sampling(Sampling::Nearest).expect("nearest");
    ctx.draw_image(&image, Point::new(2.0, 2.0)).expect("image");
    ctx.draw_image_rect(&image, Rect::new(24.0, 2.0, 40.0, 40.0))
        .expect("scaled nearest");
    ctx.set_sampling(Sampling::Linear).expect("linear");
    ctx.draw_image_rect(&image, Rect::new(70.0, 2.0, 50.0, 50.0))
        .expect("scaled linear");
    ctx.draw_image_region(
        &image,
        Rect::new(2.0, 2.0, 9.0, 7.0),
        Rect::new(4.0, 60.0, 60.0, 30.0),
    )
    .expect("region");
    ctx.transform(Transform::rotate(0.3).multiply(Transform::translate(64.0, 50.0)))
        .expect("rotate");
    ctx.set_alpha(0.7).expect("alpha");
    ctx.draw_image_rect(&image, Rect::new(-12.0, -12.0, 24.0, 24.0))
        .expect("rotated image");
}

fn clipping_and_alpha(ctx: &mut dyn DrawingContext) {
    backdrop(ctx);
    ctx.save().expect("save");
    ctx.clip_path(&star(Point::new(64.0, 48.0), 44.0, 20.0))
        .expect("clip path");
    ctx.set_alpha(0.6).expect("alpha");
    ctx.draw_rect(
        Rect::new(0.0, 0.0, W as f32, H as f32),
        &Paint::new().color(Color::rgb(255, 180, 0)),
    )
    .expect("clipped");
    ctx.restore().expect("restore");
    ctx.transform(Transform::rotate(0.2).multiply(Transform::translate(20.0, 10.0)))
        .expect("rotate");
    ctx.draw_round_rect(
        Rect::new(0.0, 0.0, 40.0, 24.0),
        6.0,
        &Paint::new().color(Color::rgb(20, 240, 200)),
    )
    .expect("rotated");
    ctx.draw_round_rect(
        Rect::new(0.0, 0.0, 40.0, 24.0),
        6.0,
        &Paint::new()
            .color(Color::rgb(255, 255, 255))
            .style(PaintStyle::Stroke)
            .stroke_width(2.0)
            .dash(&[5.0, 3.0], 0.0),
    )
    .expect("rotated stroke");
}

const SCENES: [(&str, Scene); 10] = [
    ("fill_rects", fill_rects),
    ("round_rects", round_rects),
    ("shadows", shadows),
    ("circles", circles),
    ("curves", curves),
    ("strokes", strokes),
    ("gradients", gradients),
    ("blend_modes", blend_modes),
    ("images", images),
    ("clipping_and_alpha", clipping_and_alpha),
];

const SRGB_EXPECTED: [(&str, u64); 10] = [
    ("fill_rects", 2230359471646792221),
    ("round_rects", 12605581725168624090),
    ("shadows", 12078140782710083262),
    ("circles", 15050972814409821759),
    ("curves", 7017536964161077799),
    ("strokes", 1024416218307622002),
    ("gradients", 1534848259600016250),
    ("blend_modes", 3041340318293823781),
    ("images", 5449241556334453335),
    ("clipping_and_alpha", 7335068226484685811),
];

const EXPECTED: [(&str, u64); 10] = [
    ("fill_rects", 11563369080273105812),
    ("round_rects", 5152954703917227025),
    ("shadows", 5478756034613184937),
    ("circles", 8321920840107590986),
    ("curves", 12515182723734837310),
    ("strokes", 12773984058343999605),
    ("gradients", 15044979589772743994),
    ("blend_modes", 12957557894063034917),
    ("images", 10469962840234718275),
    ("clipping_and_alpha", 16819321864856520048),
];

#[test]
fn linear_scene_hashes_are_pinned() {
    let mut changed = Vec::new();
    for ((name, scene), (expected_name, expected)) in SCENES.iter().zip(EXPECTED.iter()) {
        assert_eq!(name, expected_name);
        let hash = fnv1a(&render(BlendSpace::Linear, *scene));
        if hash != *expected {
            changed.push(format!("{name} {hash}"));
        }
    }
    assert!(
        changed.is_empty(),
        "linear scene hashes changed: {changed:?}"
    );
}

#[test]
fn srgb_scene_hashes_are_pinned() {
    let mut changed = Vec::new();
    for ((name, scene), (expected_name, expected)) in SCENES.iter().zip(SRGB_EXPECTED.iter()) {
        assert_eq!(name, expected_name);
        let hash = fnv1a(&render(BlendSpace::Srgb, *scene));
        if hash != *expected {
            changed.push(format!("{name} {hash}"));
        }
    }
    assert!(changed.is_empty(), "sRGB scene hashes changed: {changed:?}");
}
