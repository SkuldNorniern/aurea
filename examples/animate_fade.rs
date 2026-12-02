//! A panel fading in over 1.5 s with an OutCubic ease.
//! Run with `cargo run --example animate_fade`.

use std::thread::sleep;
use std::time::{Duration, Instant};

use aurea::animation::{Animation, EaseMode};
use aurea::render::{Canvas, Color, Paint, PaintStyle, Point, Rect, RendererBackend};
use aurea::{AureaResult, Window, WindowEvent};

const W: u32 = 640;
const H: u32 = 480;

fn unit_to_u8(t: f32) -> u8 {
    let t = if t.is_nan() {
        0.0
    } else {
        (t * 255.0).clamp(0.0, 255.0)
    };
    // SAFETY: NaN is 0 and the rest is clamped to u8's range above.
    unsafe { t.to_int_unchecked() }
}

fn unit_to_pct(t: f32) -> u32 {
    let t = if t.is_nan() {
        0.0
    } else {
        (t * 100.0).clamp(0.0, 100.0)
    };
    // SAFETY: NaN is 0 and the rest is clamped to u32's range above.
    unsafe { t.to_int_unchecked() }
}

fn main() -> AureaResult<()> {
    let mut window = Window::new("Animate: Fade In", W as i32, H as i32)?;

    let canvas = Canvas::new(W, H, RendererBackend::Cpu)?;
    canvas.set_background_color(Color::rgb(30, 30, 30));

    let mut draw_canvas = canvas.clone();
    window.set_content(canvas)?;

    let mut anim = Animation::new(Duration::from_millis(1500)).ease(EaseMode::OutCubic);
    let mut alpha: f32 = 0.0;
    let mut last = Instant::now();

    'main: loop {
        for event in window.poll_events() {
            if matches!(event, WindowEvent::CloseRequested) {
                break 'main;
            }
        }

        let now = Instant::now();
        let delta = now - last;
        last = now;

        if let Some(t) = anim.tick(delta) {
            alpha = t;
        }

        draw_canvas.draw(|ctx| {
            let label_paint = Paint::new()
                .color(Color::rgb(180, 180, 180))
                .style(PaintStyle::Fill);
            ctx.draw_text(
                "OutCubic fade-in (1.5 s)",
                Point::new(20.0, 30.0),
                &label_paint,
            )?;

            let a = unit_to_u8(alpha);
            let panel = Paint::new()
                .color(Color::rgba(80, 140, 220, a))
                .style(PaintStyle::Fill);
            ctx.draw_rect(Rect::new(100.0, 80.0, 440.0, 300.0), &panel)?;

            let border = Paint::new()
                .color(Color::rgba(255, 255, 255, 60))
                .style(PaintStyle::Stroke)
                .stroke_width(1.5);
            ctx.draw_rect(Rect::new(100.0, 80.0, 440.0, 300.0), &border)?;

            let pct = unit_to_pct(alpha);
            let pct_str = format!("{}%", pct);
            let pct_paint = Paint::new()
                .color(Color::rgb(220, 220, 220))
                .style(PaintStyle::Fill);
            ctx.draw_text(&pct_str, Point::new(20.0, H as f32 - 20.0), &pct_paint)?;

            Ok(())
        })?;

        window.process_frames()?;
        sleep(Duration::from_millis(8));
    }

    Ok(())
}
