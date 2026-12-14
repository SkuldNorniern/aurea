//! Where a frame goes: a window swapchain, or an offscreen texture read back after each frame.

use super::gpu_err;
use std::mem::size_of_val;
use std::slice::from_raw_parts_mut;
use std::time::Duration;

use aurea_foundation::{AureaError, AureaResult};
use zengpu::native::{NativeDevice, NativeOffscreenTarget, NativeSurface};
use zengpu::{
    BufferDesc, BufferHandle, BufferUsage, Format, GpuDevice, MemoryUsage, TextureRegion,
};

use crate::memory::smaller_buffer;
use aurea_raster::numeric::f32_to_u32_clamped;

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
}

impl Offscreen {
    pub(super) fn read_back(&mut self, device: &NativeDevice) -> AureaResult<()> {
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
        device
            .copy_texture_region_to_buffer(
                self.target.texture_handle(),
                TextureRegion::rect(0, 0, width, height),
                buffer,
                0,
                row,
            )
            .map_err(gpu_err)?
            .wait(Duration::MAX)
            .map_err(gpu_err)?;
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
        for p in &mut self.pixels {
            if (1..255).contains(&(*p >> 24)) {
                *p = unpremultiply(*p);
            }
        }
        Ok(())
    }

    pub(super) fn release(&mut self, device: &NativeDevice) {
        if let Some((buffer, _)) = self.readback.take() {
            device.destroy_buffer(buffer);
        }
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
            2,
            2,
            [
                [255, 0, 0, 255],
                [0, 0, 255, 255],
                [0, 255, 0, 255],
                [255, 255, 0, 255],
            ]
            .concat(),
        );

        let mut cpu = CpuRasterizer::new(w, h);
        cpu.init(RenderSurface::Cpu, SurfaceInfo::new(w, h, scale))
            .unwrap();
        scene(&mut *cpu.begin_frame().unwrap(), &image);
        cpu.end_frame().unwrap();

        let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(&context), w, h, scale).unwrap();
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
    fn an_unchanged_offscreen_frame_is_not_submitted_again() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), 64, 48, 1.0).unwrap();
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
}
