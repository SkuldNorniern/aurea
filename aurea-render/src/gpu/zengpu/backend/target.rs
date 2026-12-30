//! Where a frame goes: a window swapchain, or an offscreen texture read back after each frame.

use super::gpu_err;
use std::mem::size_of_val;
use std::slice::from_raw_parts_mut;
use std::time::Duration;

use aurea_foundation::{AureaError, AureaResult};
use zengpu::hal::{
    BufferDesc, BufferHandle, BufferUsage, Format, GpuDevice, MemoryUsage, TextureRegion,
};
use zengpu::native::{NativeDevice, NativeOffscreenTarget, NativeSurface};

use crate::memory::smaller_buffer;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u32_clamped;
use aurea_raster::raster::blend::BlendSpace;

/// Readback hands out BGRA, whatever a window's swapchain uses. sRGB, so blending runs in linear
/// light as on the CPU; the bytes read back are still the encoded values.
pub(super) const OFFSCREEN_FORMAT: Format = Format::Bgra8UnormSrgb;

pub(super) enum Target {
    /// A window's swapchain: presented, never read back.
    Window(Box<NativeSurface>),
    /// A texture of its own, read back after each frame.
    Offscreen(Offscreen),
}

pub(super) struct Offscreen {
    pub(super) target: NativeOffscreenTarget,
    pub(super) readback: Option<(BufferHandle, u64)>,
    pub(super) pixels: Vec<u32>,
    /// Whether `pixels` holds the last frame, so a partial frame can patch it.
    pub(super) current: bool,
    scratch: Vec<u32>,
}

impl Offscreen {
    pub(super) fn new(target: NativeOffscreenTarget) -> Self {
        Self {
            target,
            readback: None,
            pixels: Vec::new(),
            current: false,
            scratch: Vec::new(),
        }
    }

    /// Reads back what the frame drew: only `damage` when `pixels` holds the frame before it and
    /// the regions fit, else the whole target.
    pub(super) fn read_back(&mut self, device: &NativeDevice, damage: &[Rect]) -> AureaResult<()> {
        let patch = self.current && !damage.is_empty();
        self.current = false;
        if patch && self.read_regions(device, damage)? {
            self.current = true;
            return Ok(());
        }
        self.read_all(device)?;
        self.current = true;
        Ok(())
    }

    /// Patches `pixels` with `damage`; false, with `pixels` untouched, when it cannot.
    fn read_regions(&mut self, device: &NativeDevice, damage: &[Rect]) -> AureaResult<bool> {
        let (width, height) = self.target.extent();
        let full = usize::try_from(u64::from(width) * u64::from(height))
            .map_err(|_| AureaError::RenderingFailed)?;
        let Some((buffer, size)) = self.readback else {
            return Ok(false);
        };
        let mut boxes = Vec::with_capacity(damage.len());
        for r in damage {
            let (x0, y0) = (f32_to_u32_clamped(r.x), f32_to_u32_clamped(r.y));
            let x1 = f32_to_u32_clamped(r.x + r.width).min(width);
            let y1 = f32_to_u32_clamped(r.y + r.height).min(height);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let (w, h) = (x1 - x0, y1 - y0);
            if u64::from(w) * u64::from(h) * 4 > size {
                return Ok(false);
            }
            boxes.push((x0, y0, w, h));
        }
        if self.pixels.len() != full {
            return Ok(false);
        }
        for (x0, y0, w, h) in boxes {
            let count = (w as usize) * (h as usize);
            let copied = device
                .copy_texture_region_to_buffer(
                    self.target.texture_handle(),
                    TextureRegion::rect(x0, y0, w, h),
                    buffer,
                    0,
                    w * 4,
                )
                .map_err(gpu_err)?;
            device.wait(copied, Duration::MAX).map_err(gpu_err)?;
            self.scratch.resize(count, 0);
            let bytes = unsafe {
                from_raw_parts_mut(
                    self.scratch.as_mut_ptr().cast::<u8>(),
                    size_of_val(self.scratch.as_slice()),
                )
            };
            device.read_buffer_into(buffer, 0, bytes).map_err(gpu_err)?;
            let linear = is_srgb(self.target.format());
            for (row, src) in self.scratch.chunks_exact(w as usize).enumerate() {
                let at = (y0 as usize + row) * width as usize + x0 as usize;
                for (dst, &p) in self.pixels[at..at + w as usize].iter_mut().zip(src) {
                    *dst = straight(p, linear);
                }
            }
        }
        Ok(true)
    }

    fn read_all(&mut self, device: &NativeDevice) -> AureaResult<()> {
        let (width, height) = self.target.extent();
        let row = width.checked_mul(4).ok_or(AureaError::RenderingFailed)?;
        let len = u64::from(row) * u64::from(height);
        let count = usize::try_from(u64::from(width) * u64::from(height))
            .map_err(|_| AureaError::RenderingFailed)?;
        let buffer = match self.readback {
            Some((buffer, size)) if size >= len => buffer,
            stale => {
                if let Some((buffer, _)) = stale {
                    device.destroy_buffer(buffer);
                    self.readback = None;
                }
                let buffer = device
                    .create_buffer(BufferDesc {
                        size: len,
                        usage: BufferUsage::READBACK | BufferUsage::TRANSFER_DST,
                        memory: MemoryUsage::Readback,
                    })
                    .map_err(gpu_err)?;
                self.readback = Some((buffer, len));
                buffer
            }
        };
        let copied = device
            .copy_texture_region_to_buffer(
                self.target.texture_handle(),
                TextureRegion::rect(0, 0, width, height),
                buffer,
                0,
                row,
            )
            .map_err(gpu_err)?;
        device.wait(copied, Duration::MAX).map_err(gpu_err)?;
        if let Some(compact) = smaller_buffer(self.pixels.capacity(), count) {
            self.pixels = compact;
        }
        self.pixels.resize(count, 0);
        let bytes = unsafe {
            from_raw_parts_mut(
                self.pixels.as_mut_ptr().cast::<u8>(),
                size_of_val(self.pixels.as_slice()),
            )
        };
        device.read_buffer_into(buffer, 0, bytes).map_err(gpu_err)?;
        let linear = is_srgb(self.target.format());
        for p in &mut self.pixels {
            *p = straight(*p, linear);
        }
        Ok(())
    }

    pub(super) fn release(&mut self, device: &NativeDevice) {
        if let Some((buffer, _)) = self.readback.take() {
            device.destroy_buffer(buffer);
        }
    }
}

/// The offscreen format that mixes colours in `space`.
pub(super) fn offscreen_format(space: BlendSpace) -> Format {
    match space {
        BlendSpace::Srgb => Format::Bgra8Unorm,
        _ => OFFSCREEN_FORMAT,
    }
}

/// Whether blending on `format` runs in linear light.
pub(super) fn is_srgb(format: Format) -> bool {
    matches!(format, Format::Bgra8UnormSrgb | Format::Rgba8UnormSrgb)
}

/// A target pixel as straight sRGB; opaque and clear pixels already are. `linear` when the target
/// holds colour in linear light.
fn straight(p: u32, linear: bool) -> u32 {
    if !(1..255).contains(&(p >> 24)) {
        p
    } else if linear {
        unpremultiply(p)
    } else {
        let a = f32::from((p >> 24) as u8);
        let channel = |shift: u32| {
            let c = f32::from(((p >> shift) & 0xFF) as u8);
            f32_to_u32_clamped(c * 255.0 / a + 0.5).min(255)
        };
        (p & 0xFF00_0000) | channel(16) << 16 | channel(8) << 8 | channel(0)
    }
}

/// A pixel as the target holds it, colour premultiplied in linear light, as straight sRGB.
fn unpremultiply(p: u32) -> u32 {
    let a = (p >> 24) as f32 / 255.0;
    let channel = |shift: u32| {
        let c = ((p >> shift) & 0xFF) as f32 / 255.0;
        let linear = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
        let l = (linear / a).min(1.0);
        let encoded = if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        f32_to_u32_clamped(encoded * 255.0 + 0.5)
    };
    (p & 0xFF00_0000) | channel(16) << 16 | channel(8) << 8 | channel(0)
}

#[cfg(test)]
mod tests {
    use super::super::{ZenGpuContext, ZenGpuRenderer};
    use super::*;
    use crate::cpu::CpuRasterizer;
    use crate::renderer::FrameOutcome;
    use crate::renderer::{DrawingContext, Renderer};
    use crate::surface::{Surface as RenderSurface, SurfaceInfo};
    use crate::types::{Image, Sampling};
    use aurea_raster::geometry::point::Point;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::PaintStyle;
    use aurea_raster::paint::color::Color;
    use std::sync::Arc;

    fn scene(ctx: &mut dyn DrawingContext, image: &Image) {
        ctx.clear(Color::rgb(20, 24, 30)).unwrap();
        ctx.draw_rect(
            Rect::new(3.0, 4.0, 22.0, 9.0),
            &Paint::new().color(Color::rgb(200, 60, 40)),
        )
        .unwrap();
        let border = Paint::new()
            .color(Color::rgb(240, 240, 240))
            .style(PaintStyle::Stroke)
            .stroke_width(1.0);
        ctx.set_pixel_snap(true).unwrap();
        ctx.draw_rect(Rect::new(2.0, 16.0, 30.0, 10.0), &border)
            .unwrap();
        ctx.set_pixel_snap(false).unwrap();
        ctx.draw_circle(
            Point::new(33.0, 8.0),
            5.0,
            &Paint::new().color(Color::rgb(60, 180, 90)),
        )
        .unwrap();
        ctx.set_sampling(Sampling::Nearest).unwrap();
        ctx.draw_image_rect(image, Rect::new(6.0, 18.0, 8.0, 6.0))
            .unwrap();
    }

    #[test]
    #[allow(clippy::cognitive_complexity)] // Pixel oracle and resource reuse share the same scene.
    fn offscreen_frames_match_the_cpu_at_150_percent() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let (w, h, scale) = (40, 30, 1.5);
        let image = Image::new(
            (2, 2),
            [
                [255, 0, 0, 255],
                [0, 0, 255, 255],
                [0, 255, 0, 255],
                [255, 255, 0, 255],
            ]
            .concat(),
        );

        let mut cpu = CpuRasterizer::with_size((w, h));
        cpu.init(RenderSurface::Cpu, SurfaceInfo::with_size((w, h), scale))
            .unwrap();
        scene(&mut *cpu.begin_frame().unwrap(), &image);
        cpu.end_frame().unwrap();

        let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(&context), (w, h), scale).unwrap();
        scene(&mut *gpu.begin_frame().unwrap(), &image);
        assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);

        let want = cpu.frame_output().expect("cpu frame");
        let got = gpu.frame_output().expect("gpu frame");
        assert_eq!((got.width, got.height), (60, 45));
        assert_eq!((got.width, got.height), (want.width, want.height));
        let channel = |p: u32, s: u32| (p >> s) & 0xFF;
        let mut off = 0;
        for (i, (&a, &b)) in got.words().iter().zip(want.words()).enumerate() {
            let worst = [0, 8, 16]
                .iter()
                .map(|&s| channel(a, s).abs_diff(channel(b, s)))
                .max()
                .unwrap_or(0);
            if worst > 48 {
                off += 1;
                assert!(
                    off <= 12,
                    "pixel {} {}: gpu {a:08x} cpu {b:08x}",
                    i % 60,
                    i / 60
                );
            }
        }

        let backend = gpu.backend();
        let Target::Offscreen(first) = &backend.target else {
            unreachable!("made offscreen")
        };
        let (buffer, storage) = (first.readback.map(|r| r.0), first.pixels.as_ptr());
        scene(&mut *gpu.begin_frame().unwrap(), &image);
        gpu.end_frame().unwrap();
        let Target::Offscreen(second) = &gpu.backend().target else {
            unreachable!("made offscreen")
        };
        assert_eq!(second.readback.map(|r| r.0), buffer);
        assert_eq!(second.pixels.as_ptr(), storage);

        let shown = gpu.frame_output().expect("shown").words().to_vec();
        assert!(gpu.backend().rect_buf.reserved_bytes() > 0);
        assert!(gpu.backend().image_buf.reserved_bytes() > 0);
        gpu.trim_memory();
        assert_eq!(gpu.backend().rect_buf.reserved_bytes(), 0);
        assert_eq!(gpu.backend().image_buf.reserved_bytes(), 0);
        assert_eq!(gpu.backend().image_instances.capacity(), 0);
        assert_eq!(gpu.frame_output().expect("kept frame").words(), shown);
        {
            let mut ctx = gpu.begin_frame().expect("after trim");
            scene(&mut *ctx, &image);
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 4.0, 4.0),
                &Paint::new().color(Color::rgb(255, 0, 0)),
            )
            .expect("changed frame");
        }
        assert_eq!(gpu.end_frame().expect("rebuilt"), FrameOutcome::Presented);
        assert_eq!(
            gpu.frame_output().expect("new frame").words()[0],
            0xFFFF0000
        );
        assert!(gpu.backend().rect_buf.reserved_bytes() > 0);
        assert!(gpu.backend().image_buf.reserved_bytes() > 0);
    }

    #[test]
    fn a_partial_frame_reads_back_to_the_pixels_of_a_whole_one() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let frame = |gpu: &mut ZenGpuRenderer, x: f32| {
            {
                let mut ctx = gpu.begin_frame().unwrap();
                ctx.clear(Color::rgb(20, 24, 30)).unwrap();
                ctx.draw_rect(
                    Rect::new(40.0, 30.0, 50.0, 20.0),
                    &Paint::new().color(Color::rgb(30, 90, 200)),
                )
                .unwrap();
                ctx.draw_circle(
                    Point::new(x, 20.0),
                    7.5,
                    &Paint::new().color(Color::rgba(240, 120, 40, 150)),
                )
                .unwrap();
            }
            gpu.end_frame().unwrap()
        };
        let mut part = ZenGpuRenderer::offscreen(Arc::clone(&context), (128, 96), 1.0).unwrap();
        assert_eq!(frame(&mut part, 20.0), FrameOutcome::Presented);
        assert!(part.last_redraw().is_empty());
        assert_eq!(frame(&mut part, 60.3), FrameOutcome::Presented);
        assert!(!part.last_redraw().is_empty(), "the move redraws regions");

        let mut whole = ZenGpuRenderer::offscreen(context, (128, 96), 1.0).unwrap();
        assert_eq!(frame(&mut whole, 60.3), FrameOutcome::Presented);
        assert!(whole.last_redraw().is_empty());
        assert_eq!(
            part.frame_output().unwrap().words(),
            whole.frame_output().unwrap().words()
        );
    }

    #[test]
    fn an_unchanged_offscreen_frame_is_not_submitted_again() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (64, 48), 1.0).unwrap();
        let frame = |gpu: &mut ZenGpuRenderer, x: f32| {
            {
                let mut ctx = gpu.begin_frame().unwrap();
                ctx.clear(Color::rgb(20, 24, 30)).unwrap();
                ctx.draw_rect(
                    Rect::new(x, 4.0, 22.0, 9.0),
                    &Paint::new().color(Color::rgb(200, 60, 40)),
                )
                .unwrap();
            }
            gpu.end_frame().unwrap()
        };
        assert_eq!(frame(&mut gpu, 3.0), FrameOutcome::Presented);
        let first = gpu.frame_output().expect("first pixels").words().to_vec();
        assert_eq!(frame(&mut gpu, 3.0), FrameOutcome::Unchanged);
        assert_eq!(gpu.frame_output().expect("kept pixels").words(), &first[..]);
        assert_eq!(frame(&mut gpu, 5.0), FrameOutcome::Presented);
        assert_ne!(gpu.frame_output().expect("new pixels").words(), &first[..]);
    }

    #[test]
    fn gpu_blends_in_the_space_it_is_set_to_as_the_cpu_does() {
        use crate::types::Image;
        use aurea_raster::raster::blend::BlendSpace;
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let image = Image::new((1, 1), [255, 255, 255, 128].to_vec());
        let draw = |ctx: &mut dyn DrawingContext| {
            ctx.clear(Color::rgb(0, 0, 0)).unwrap();
            let half = Paint::new().color(Color::rgba(255, 255, 255, 128));
            ctx.draw_rect(Rect::new(0.0, 0.0, 8.0, 8.0), &half).unwrap();
            ctx.set_sampling(Sampling::Nearest).unwrap();
            ctx.draw_image_rect(&image, Rect::new(8.0, 0.0, 8.0, 8.0))
                .unwrap();
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(&context), (16, 8), 1.0).unwrap();
        // linear first, then each way, so a change of space on a live renderer is covered
        for space in [BlendSpace::Linear, BlendSpace::Srgb, BlendSpace::Linear] {
            let mut cpu = CpuRasterizer::with_size((16, 8));
            cpu.set_blend_space(space);
            cpu.init(RenderSurface::Cpu, SurfaceInfo::with_size((16, 8), 1.0))
                .unwrap();
            draw(&mut *cpu.begin_frame().unwrap());
            cpu.end_frame().unwrap();

            gpu.set_blend_space(space);
            draw(&mut *gpu.begin_frame().unwrap());
            gpu.end_frame().unwrap();
            let got = gpu.frame_output().expect("gpu frame").words().to_vec();
            let want = cpu.frame_output().expect("cpu frame").words().to_vec();
            for (x, label) in [(4, "rect"), (12, "image")] {
                let (g, w) = (got[3 * 16 + x], want[3 * 16 + x]);
                for shift in [0, 8, 16] {
                    let (g, w) = ((g >> shift) & 0xFF, (w >> shift) & 0xFF);
                    assert!(g.abs_diff(w) <= 2, "{space:?} {label}: gpu {g} cpu {w}");
                }
            }
        }
    }
}
