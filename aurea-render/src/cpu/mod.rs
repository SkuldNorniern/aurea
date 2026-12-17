//! CPU raster backend: [`CpuRasterizer`] draws display lists, repainting only what changed.

mod bands;
mod counters;
pub(crate) mod damage;
mod pool;
pub mod raster;
pub mod rasterizer;
mod tiles;

#[cfg(feature = "std")]
pub use crate::recording::warm_text;
pub use crate::recording::{
    RecordingContext, face_data, face_synthetic, font_covers, font_metrics, font_synthetic,
    glyph_coverage, glyph_ink_rows, glyph_outline, layout_runs, layout_text, measure_text,
    shape_text,
};
pub use crate::scene::hit_test::{self, *};
pub use aurea_raster::clip::ClipBox;
pub use counters::{CommandKind, FrameCounters, KindTiming};
pub use rasterizer::*;

#[cfg(test)]
use crate::{Color, DrawingContext, Paint, PaintStyle, Renderer, Surface, SurfaceInfo};
#[cfg(test)]
use aurea_math::round;

#[cfg(test)]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn f32_to_u32(v: f32) -> u32 {
    round(v).max(0.0) as u32
}

#[cfg(test)]
pub(crate) const W: u32 = 32;

#[cfg(test)]
pub(crate) const H: u32 = 32;

#[cfg(test)]
pub(crate) fn render(draw: impl FnOnce(&mut dyn DrawingContext)) -> Vec<u32> {
    render_scaled(1.0, draw)
}

#[cfg(test)]
pub(crate) fn render_scaled(scale: f32, draw: impl FnOnce(&mut dyn DrawingContext)) -> Vec<u32> {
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

#[cfg(test)]
pub(crate) fn px(buf: &[u32], x: u32, y: u32) -> u32 {
    buf[(y * W + x) as usize]
}

#[cfg(test)]
pub(crate) fn dump(buf: &[u32]) -> String {
    let mut s = String::from("\n");
    for y in 0..H {
        for x in 0..W {
            s.push(if px(buf, x, y) >> 24 == 0 { '.' } else { '#' });
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
pub(crate) fn assert_px(buf: &[u32], x: u32, y: u32, expected: u32) {
    let actual = px(buf, x, y);
    assert_eq!(
        actual,
        expected,
        "pixel ({x}, {y}) was {actual:#010x}, expected {expected:#010x}{}",
        dump(buf)
    );
}

#[cfg(test)]
pub(crate) fn opaque(color: Color) -> u32 {
    (0xFFu32 << 24) | (u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)
}

#[cfg(test)]
pub(crate) const RED: Color = Color {
    r: 255,
    g: 0,
    b: 0,
    a: 255,
};

#[cfg(test)]
pub(crate) fn fill(color: Color) -> Paint {
    let mut p = Paint::new();
    p.color = color;
    p
}

#[cfg(test)]
pub(crate) fn stroke(color: Color, width: f32) -> Paint {
    Paint::new()
        .color(color)
        .style(PaintStyle::Stroke)
        .stroke_width(width)
}
