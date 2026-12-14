//! Frame cost on an offscreen ZenGPU canvas: a tiled canvas zoomed under a changing label.
//! Then times partial against whole redraws by damage size. Reports the median and the slowest
//! frame. Needs a GPU, and prints "no GPU here" without one.
//! Ends with the small-canvas costs, CPU against GPU, behind the rule in `Canvas::new_preferring_gpu`.
//! Run with `cargo bench --bench gpu --features zengpu`.

use std::sync::Arc;
use std::time::Instant;

use aurea::AureaResult;
use aurea::render::{
    Color, CpuRasterizer, DrawingContext, Font, Image, Paint, Point, Rect, Renderer, Sampling,
    Surface, SurfaceInfo, ZenGpuContext, ZenGpuRenderer,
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
    let (mut same_recording, mut same_end) = (Vec::new(), Vec::new());
    for seed in 0..6_u32 {
        let fresh: Vec<Image> = (0..72).map(|i| tile(1000 * (seed + 1) + i)).collect();
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        zoomed(&mut *ctx, &fresh, 1.0, &font)?;
        drop(ctx);
        let recorded = start.elapsed().as_secs_f64() * 1e3;
        gpu.end_frame()?;
        let total = start.elapsed().as_secs_f64() * 1e3;
        same_recording.push(recorded);
        same_end.push(total - recorded);
        same_frame.push(total);
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        zoomed(&mut *ctx, &fresh, 1.01, &font)?;
        drop(ctx);
        gpu.end_frame()?;
        settled.push(start.elapsed().as_secs_f64() * 1e3);
    }
    report("72 new tiles", same_frame);
    report("  of it, recording", same_recording);
    report("  of it, end_frame", same_end);
    report("  the frame after", settled);
    let mut pan = Vec::new();
    for _ in 0..120 {
        pan.push(frame(&mut gpu, 1.0)?.1);
    }
    report("unchanged", pan);
    let context = gpu_context()?;
    small_canvases(&context)?;
    partial_redraws(&context)
}

/// A small widget's frame: a clear, rounded rects, a label, an icon-sized image.
fn widget(
    ctx: &mut dyn DrawingContext,
    side: u32,
    font: &Font,
    icon: &Image,
    flip: bool,
) -> AureaResult<()> {
    let s = side as f32;
    ctx.clear(Color::rgb(30, 30, 36))?;
    let shade = if flip { 120 } else { 90 };
    let fill = |r, g, b| Paint::new().color(Color::rgb(r, g, b));
    let pad = s * 0.08;
    ctx.draw_round_rect(
        Rect::new(pad, pad, s - 2.0 * pad, s * 0.3),
        s * 0.06,
        &fill(shade, 140, 220),
    )?;
    ctx.draw_round_rect(
        Rect::new(pad, s * 0.5, s * 0.4, s * 0.2),
        s * 0.05,
        &fill(70, 170, 110),
    )?;
    ctx.draw_round_rect(
        Rect::new(s * 0.52, s * 0.5, s * 0.4, s * 0.2),
        s * 0.05,
        &fill(200, 90, 90),
    )?;
    ctx.draw_text_with_font(
        "Label",
        Point::new(pad * 2.0, s * 0.2),
        font,
        &fill(240, 240, 240),
    )?;
    ctx.draw_image_rect(icon, Rect::new(pad, s * 0.8, 16.0, 16.0))
}

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// What a small canvas costs on the CPU and on ZenGPU, to set the size under which
/// `Canvas::new_preferring_gpu` draws on the CPU. Median of 300 frames after 30 of warmup. The
/// GPU frame is an offscreen one, so it includes the readback a window does not do.
///
/// Memory is the retained target: the CPU's frame buffer is 4 bytes a pixel; the GPU target is a
/// 4-byte BGRA texture, and a window holds a swap chain of them, counted here at 3. The GPU's
/// shared device, pipelines and glyph atlas are not per canvas and are left out.
fn small_canvases(context: &Arc<ZenGpuContext>) -> AureaResult<()> {
    println!(
        "
small canvas, ms and MiB
{:>5}  {:>9}  {:>10}  {:>9}  {:>9}  {:>9}  {:>9}",
        "side", "cpu frame", "gpu create", "gpu frame", "cpu MiB", "gpu MiB", "gpu x3 MiB"
    );
    let font = Font::new("", 12.0);
    let icon = Image::new(
        16,
        16,
        (0..16 * 16_u32)
            .flat_map(|i| {
                let v = u8::try_from(i % 256).unwrap_or(0);
                [v, 255 - v, 128, 255]
            })
            .collect(),
    );
    for side in [32_u32, 64, 128, 256, 512] {
        let mut cpu = CpuRasterizer::new(side, side);
        cpu.init(
            Surface::Cpu,
            SurfaceInfo {
                width: side,
                height: side,
                scale_factor: 1.0,
                pixels: None,
            },
        )?;
        let mut cpu_times = Vec::new();
        for frame in 0..330_u32 {
            let start = Instant::now();
            let mut ctx = cpu.begin_frame()?;
            widget(&mut *ctx, side, &font, &icon, frame % 2 == 1)?;
            drop(ctx);
            cpu.end_frame()?;
            if frame >= 30 {
                cpu_times.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }

        // the first creation builds pipelines for the format; it is not the per-canvas cost
        drop(ZenGpuRenderer::offscreen(
            Arc::clone(context),
            side,
            side,
            1.0,
        )?);
        let mut create = Vec::new();
        for _ in 0..30 {
            let start = Instant::now();
            let gpu = ZenGpuRenderer::offscreen(Arc::clone(context), side, side, 1.0)?;
            create.push(start.elapsed().as_secs_f64() * 1e3);
            drop(gpu);
        }
        let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(context), side, side, 1.0)?;
        let mut gpu_times = Vec::new();
        for frame in 0..330_u32 {
            let start = Instant::now();
            let mut ctx = gpu.begin_frame()?;
            widget(&mut *ctx, side, &font, &icon, frame % 2 == 1)?;
            drop(ctx);
            gpu.end_frame()?;
            if frame >= 30 {
                gpu_times.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }

        let target = u64::from(side) * u64::from(side) * 4;
        println!(
            "{side:>5}  {:>9.3}  {:>10.3}  {:>9.3}  {:>9.3}  {:>9.3}  {:>9.3}",
            median(cpu_times),
            median(create),
            median(gpu_times),
            mib(target),
            mib(target),
            mib(target * 3)
        );
    }
    Ok(())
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

/// Median frame time over 300 frames after 30 of warmup, and the regions the last frame redrew
/// (none: it went whole). `share` is the damage share limit: 0.0 forces whole, 1.0 forces partial.
fn damage_median(
    context: &Arc<ZenGpuContext>,
    (w, h): (u32, u32),
    rects: &[Rect],
    share: f32,
) -> AureaResult<(f64, usize)> {
    let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(context), w, h, 1.0)?;
    gpu.set_damage_share_limit(share);
    let font = Font::new("", 12.0);
    let mut times = Vec::new();
    for frame in 0..330_u32 {
        let start = Instant::now();
        let mut ctx = gpu.begin_frame()?;
        busy(&mut *ctx, w as f32, h as f32, &font, rects, frame % 2 == 1)?;
        drop(ctx);
        gpu.end_frame()?;
        if frame >= 30 {
            times.push(start.elapsed().as_secs_f64() * 1e3);
        }
    }
    times.sort_by(f64::total_cmp);
    Ok((times[times.len() / 2], gpu.last_redraw().len()))
}

/// "12.34 3r" for a partial frame of three regions, "12.34 whole" for a whole one.
fn path((ms, regions): (f64, usize)) -> String {
    match regions {
        0 => format!("{ms:>6.2} whole"),
        n => format!("{ms:>6.2} {n}r   "),
    }
}

/// Partial against whole redraws, by target size, damage share and rect layout: the default
/// policy, then partial and whole forced, with the path each frame took. The offscreen target is
/// its own kept frame, so the partial path applies; the "tiny" row is the floor.
fn partial_redraws(context: &Arc<ZenGpuContext>) -> AureaResult<()> {
    println!(
        "
partial redraw, median ms of 300 frames (default policy | forced partial | forced whole)"
    );
    for size in [(1280, 800), (2560, 1600), (3840, 2160)] {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let tiny = [Rect::new(100.0, 100.0, 16.0, 16.0)];
        let floor = damage_median(context, size, &tiny, 0.25)?;
        println!("{}x{}  tiny damage floor {}", size.0, size.1, path(floor));
        for (name, n, overlap) in [
            ("1 rect", 1, false),
            ("4 apart", 4, false),
            ("4 over", 4, true),
            ("8 apart", 8, false),
        ] {
            for share in [0.05, 0.25, 0.45, 0.6] {
                let rects = damage_rects(w, h, share, n, overlap);
                let auto = damage_median(context, size, &rects, 0.25)?;
                let part = damage_median(context, size, &rects, 1.0)?;
                let whole = damage_median(context, size, &rects, 0.0)?;
                println!(
                    "  {name:<8} {:>2.0}%: {} | {} | {}",
                    share * 100.0,
                    path(auto),
                    path(part),
                    path(whole)
                );
            }
        }
    }
    Ok(())
}
