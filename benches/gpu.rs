//! Frame cost on an offscreen ZenGPU canvas: a tiled canvas zoomed under a changing label.
//! Then times partial against whole redraws by damage size. Reports the median and the slowest
//! frame. Needs a GPU, and prints "no GPU here" without one.
//! Run with `cargo bench --bench gpu --features zengpu`.

use std::sync::Arc;
use std::time::Instant;

use aurea::AureaResult;
use aurea::render::{
    Color, DrawingContext, Font, Image, Paint, Point, Rect, Renderer, Sampling, ZenGpuContext,
    ZenGpuRenderer,
};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1200;
const TILE: u32 = 256;

fn tile(seed: u32) -> Image {
    let data = (0..TILE * TILE)
        .flat_map(|i| {
            let shade = |by: u32| u8::try_from((i.wrapping_mul(by) ^ seed) % 251).unwrap_or(0);
            [shade(3), shade(5), shade(7), 255]
        })
        .collect();
    Image::new(TILE, TILE, data)
}

fn zoomed(
    ctx: &mut dyn DrawingContext,
    tiles: &[Image],
    zoom: f32,
    font: &Font,
) -> AureaResult<()> {
    ctx.clear(Color::rgb(20, 20, 24))?;
    ctx.set_sampling(Sampling::Smooth)?;
    let whole = Rect::new(0.0, 0.0, TILE as f32, TILE as f32);
    let side = TILE as f32 * zoom;
    for (i, image) in tiles.iter().enumerate() {
        let (row, col) = (i / 9, i % 9);
        let at = Rect::new(col as f32 * side, row as f32 * side, side, side);
        ctx.draw_image_region(image, whole, at)?;
    }
    let text = Paint::new().color(Color::rgb(230, 230, 230));
    let label = format!("{:.0}%", zoom * 100.0);
    ctx.draw_text_with_font(&label, Point::new(20.0, 30.0), font, &text)
}

fn report(name: &str, mut times: Vec<f64>) {
    let first = times[0];
    times.sort_by(f64::total_cmp);
    println!(
        "{name:<24} first {first:>8.2}  median {:>7.2}  slowest {:>8.2} ms",
        times[times.len() / 2],
        times[times.len() - 1]
    );
}

fn main() -> AureaResult<()> {
    let Ok(context) = ZenGpuContext::new() else {
        println!("no GPU here");
        return Ok(());
    };
    let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), WIDTH, HEIGHT, 1.0)?;
    let tiles: Vec<Image> = (0..72).map(tile).collect();
    let font = Font::new("", 14.0);

    let frame = |gpu: &mut ZenGpuRenderer, zoom: f32| -> AureaResult<(f64, f64)> {
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        zoomed(&mut *ctx, &tiles, zoom, &font)?;
        drop(ctx);
        let recorded = start.elapsed().as_secs_f64() * 1e3;
        gpu.end_frame()?;
        Ok((recorded, start.elapsed().as_secs_f64() * 1e3))
    };

    let (_, upload) = frame(&mut gpu, 1.0)?;
    println!("{:<24} {upload:>8.2} ms", "first frame, all uploads");
    // Zoom steps repeat every 60 frames. The second pass draws labels the first one already drew.
    for pass in ["zoom, new labels", "zoom, seen labels"] {
        let mut recording = Vec::new();
        let mut totals = Vec::new();
        for step in 0..120_u16 {
            let zoom = 0.4 + f32::from(step % 60) * 0.02;
            let (recorded, total) = frame(&mut gpu, zoom)?;
            recording.push(recorded);
            totals.push(total);
        }
        report(pass, totals);
        report("  of it, recording", recording);
    }
    // A zoom onto a new pyramid level brings tiles the device has not seen.
    // The frame after reuses them.
    let (mut same_frame, mut settled) = (Vec::new(), Vec::new());
    for seed in 0..6_u32 {
        let fresh: Vec<Image> = (0..72).map(|i| tile(1000 * (seed + 1) + i)).collect();
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        zoomed(&mut *ctx, &fresh, 1.0, &font)?;
        drop(ctx);
        gpu.end_frame()?;
        same_frame.push(start.elapsed().as_secs_f64() * 1e3);
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        zoomed(&mut *ctx, &fresh, 1.01, &font)?;
        drop(ctx);
        gpu.end_frame()?;
        settled.push(start.elapsed().as_secs_f64() * 1e3);
    }
    report("72 new tiles", same_frame);
    report("  the frame after", settled);
    let mut pan = Vec::new();
    for _ in 0..120 {
        pan.push(frame(&mut gpu, 1.0)?.1);
    }
    report("unchanged", pan);
    partial_redraws(&gpu_context()?)
}

fn gpu_context() -> AureaResult<Arc<ZenGpuContext>> {
    Ok(Arc::new(ZenGpuContext::new()?))
}

/// The grid and labels under the damage; the rects flip colour each frame.
fn busy(
    ctx: &mut dyn DrawingContext,
    w: f32,
    h: f32,
    font: &Font,
    hit: &[Rect],
    flip: bool,
) -> AureaResult<()> {
    ctx.clear(Color::rgb(20, 20, 24))?;
    let grid = 20_u8;
    let (cw, ch) = (w / f32::from(grid), h / f32::from(grid));
    let text = Paint::new().color(Color::rgb(230, 230, 230));
    for row in 0..grid {
        for col in 0..grid {
            let tint = Color::rgb(
                row.wrapping_mul(13),
                col.wrapping_mul(7),
                (row + col).wrapping_mul(5),
            );
            let at = Rect::new(
                f32::from(col) * cw + 2.0,
                f32::from(row) * ch + 2.0,
                cw - 4.0,
                ch - 4.0,
            );
            ctx.draw_rect(at, &Paint::new().color(tint))?;
            ctx.draw_text_with_font("cell", Point::new(at.x + 4.0, at.y + 16.0), font, &text)?;
        }
    }
    let shade = if flip { 255 } else { 90 };
    for r in hit {
        ctx.draw_rect(*r, &Paint::new().color(Color::rgb(shade, 64, 64)))?;
    }
    Ok(())
}

/// `n` rects of `share / n` of the target each: apart, or each over half of the last.
fn damage_rects(w: f32, h: f32, share: f32, n: usize, overlap: bool) -> Vec<Rect> {
    let scale = (share / n as f32).sqrt();
    let (rw, rh) = (w * scale, h * scale);
    let cols = if overlap { n } else { n.div_ceil(2) };
    (0..n)
        .map(|i| {
            if overlap {
                let step = rw * 0.5;
                Rect::new(
                    w * 0.1 + step * i as f32,
                    h * 0.1 + rh * 0.5 * i as f32,
                    rw,
                    rh,
                )
            } else {
                let (c, r) = (i % cols, i / cols);
                let (gw, gh) = (w / cols as f32, h / n.div_ceil(cols) as f32);
                Rect::new(
                    c as f32 * gw + (gw - rw) / 2.0,
                    r as f32 * gh + (gh - rh) / 2.0,
                    rw,
                    rh,
                )
            }
        })
        .collect()
}

/// Median frame time over 300 frames after 30 of warmup. `whole` hints the full target as
/// damaged, which sends the frame down the whole-redraw path.
fn damage_median(
    context: &Arc<ZenGpuContext>,
    (w, h): (u32, u32),
    rects: &[Rect],
    whole: bool,
) -> AureaResult<f64> {
    let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(context), w, h, 1.0)?;
    let font = Font::new("", 12.0);
    let mut times = Vec::new();
    for frame in 0..330_u32 {
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        busy(&mut *ctx, w as f32, h as f32, &font, rects, frame % 2 == 1)?;
        drop(ctx);
        if whole {
            gpu.set_damage(Some(Rect::new(0.0, 0.0, w as f32, h as f32)));
        }
        gpu.end_frame()?;
        if frame >= 30 {
            times.push(start.elapsed().as_secs_f64() * 1e3);
        }
    }
    times.sort_by(f64::total_cmp);
    Ok(times[times.len() / 2])
}

/// Partial against whole redraws, by target size, damage share and rect layout. The offscreen
/// target is its own kept frame, so the partial path applies; it reads the whole frame back each
/// time, which the "tiny" row shows as the floor.
fn partial_redraws(context: &Arc<ZenGpuContext>) -> AureaResult<()> {
    println!(
        "
partial redraw, median ms of 300 frames (partial / whole)"
    );
    for size in [(1280, 800), (2560, 1600), (3840, 2160)] {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let tiny = [Rect::new(100.0, 100.0, 16.0, 16.0)];
        let floor = damage_median(context, size, &tiny, false)?;
        println!("{}x{}  tiny damage floor {floor:.2}", size.0, size.1);
        for (name, n, overlap) in [
            ("1 rect", 1, false),
            ("4 apart", 4, false),
            ("4 over", 4, true),
            ("8 apart", 8, false),
        ] {
            let mut line = format!("  {name:<8}");
            for share in [0.05, 0.25, 0.45, 0.6] {
                let rects = damage_rects(w, h, share, n, overlap);
                let part = damage_median(context, size, &rects, false)?;
                let whole = damage_median(context, size, &rects, true)?;
                line += &format!("  {:>2.0}%: {part:>6.2}/{whole:>6.2}", share * 100.0);
            }
            println!("{line}");
        }
    }
    Ok(())
}
