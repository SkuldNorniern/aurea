//! Backdrops: the scratch targets, and the region and passes that frost what is under a shape.

use super::gpu_err;
use super::present::padded;
use zengpu::hal::TargetHandle;

use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u32_clamped;
use mantissa::{ceil, floor};
use zengpu::hal::{Format, SamplerHandle};
use zengpu::native::{NativeDevice, NativeOffscreenTarget};

use crate::gpu::batch::BackdropDraw;
use crate::gpu::batch::BackdropStep;

/// What a frame with backdrops draws through. The scene is kept only for a window, which cannot
/// be sampled. Two ping textures take turns for the blur passes. Each pairs a target with its slot.
pub(super) struct BackdropTargets {
    pub(super) scene: Option<(NativeOffscreenTarget, u32)>,
    pub(super) ping: [(NativeOffscreenTarget, u32); 2],
}

impl BackdropTargets {
    pub(super) fn new(
        device: &NativeDevice,
        sampler: SamplerHandle,
        format: Format,
        size: (u32, u32),
        window: bool,
    ) -> AureaResult<Self> {
        let (w, h) = Self::alloc(size, window);
        let make = || -> AureaResult<(NativeOffscreenTarget, u32)> {
            let target = NativeOffscreenTarget::new(device, format, w, h).map_err(gpu_err)?;
            let slot = device
                .bind_texture(target.texture_handle(), sampler)
                .ok_or(AureaError::RenderingFailed)?;
            Ok((target, slot))
        };
        Ok(Self {
            scene: if window { Some(make()?) } else { None },
            ping: [make()?, make()?],
        })
    }

    pub(super) fn fits(&self, format: Format, size: (u32, u32), window: bool) -> bool {
        let (target, _) = &self.ping[0];
        target.format() == format
            && target.extent() == Self::alloc(size, window)
            && self.scene.is_some() == window
    }

    /// The texture size for a frame of `size`: a window's is padded to blocks, so a live resize
    /// keeps its textures. An offscreen target's scene is its own texture, which is exact.
    fn alloc(size: (u32, u32), window: bool) -> (u32, u32) {
        if window { padded(size) } else { size }
    }

    /// The size of the textures, which a draw divides pixel positions by to sample them.
    pub(super) fn extent(&self) -> (u32, u32) {
        self.ping[0].0.extent()
    }

    pub(super) fn ping(&self) -> [(TargetHandle, u32); 2] {
        self.ping
            .each_ref()
            .map(|(t, slot)| (t.target_handle(), *slot))
    }
}

/// The pixels a backdrop reads: its bounds inside its clip, grown by its reach, inside the target.
pub(super) fn backdrop_region(
    draw: &BackdropDraw,
    clip: Option<Rect>,
    (vw, vh): (f32, f32),
) -> Option<[f32; 4]> {
    let b = draw.bounds;
    let (mut x0, mut y0, mut x1, mut y1) = (b.x, b.y, b.x + b.width, b.y + b.height);
    if let Some(c) = clip {
        x0 = x0.max(c.x);
        y0 = y0.max(c.y);
        x1 = x1.min(c.x + c.width);
        y1 = y1.min(c.y + c.height);
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let reach = draw.reach as f32;
    let region = [
        (floor(x0) - reach).max(0.0),
        (floor(y0) - reach).max(0.0),
        (ceil(x1) + reach).min(vw),
        (ceil(y1) + reach).min(vh),
    ];
    (region[2] > region[0] && region[3] > region[1]).then_some(region)
}

/// The passes a backdrop runs over a region `extent` pixels at its widest: a blur is three box
/// passes along x then three along y, a colour step one pass through its matrix. With no steps,
/// one plain copy.
pub(super) fn backdrop_passes(
    draw: &BackdropDraw,
    extent: f32,
) -> Vec<(u32, [f32; 2], Option<[f32; 12]>)> {
    let mut passes = Vec::new();
    for step in &draw.steps {
        match *step {
            BackdropStep::Blur(half) => {
                // a box wider than the region sees no more of it, only takes longer
                let half = half.min(f32_to_u32_clamped(extent));
                passes.extend([(half, [1.0, 0.0], None); 3]);
                passes.extend([(half, [0.0, 1.0], None); 3]);
            }
            BackdropStep::Colour(m) => passes.push((0, [1.0, 0.0], Some(m))),
        }
    }
    if passes.is_empty() {
        passes.push((0, [1.0, 0.0], None));
    }
    passes
}

#[cfg(test)]
mod tests {
    use super::super::{ZenGpuContext, ZenGpuRenderer};
    use crate::cpu::CpuRasterizer;
    use crate::effect::Effect;
    use crate::renderer::FrameOutcome;
    use crate::renderer::{DrawingContext, Renderer};
    use crate::surface::{Surface as RenderSurface, SurfaceInfo};
    use aurea_raster::geometry::path::Path;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::color::Color;
    use std::sync::Arc;

    /// Frost on stripes: the GPU frame matches the CPU one, inside the shape and around it.
    #[test]
    fn backdrops_match_the_cpu() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let (w, h) = (96, 64);
        let draw = |ctx: &mut dyn DrawingContext| {
            ctx.clear(Color::rgb(255, 255, 255)).unwrap();
            for i in 0..24 {
                let colour = if i % 2 == 0 {
                    Color::rgb(220, 40, 40)
                } else {
                    Color::rgb(40, 60, 220)
                };
                ctx.draw_rect(
                    Rect::new(i as f32 * 4.0, 0.0, 4.0, 64.0),
                    &Paint::new().color(colour),
                )
                .unwrap();
            }
            let glass = Path::rounded_rect(Rect::new(20.0, 14.0, 56.0, 36.0), 10.0);
            ctx.backdrop(
                &glass,
                &[
                    Effect::Blur(9.0),
                    Effect::Saturate(1.4),
                    Effect::Tint(Color::rgba(255, 255, 255, 40)),
                ],
            )
            .unwrap();
            // Partly off the frame. Brightness runs before the blur.
            let corner = Path::rounded_rect(Rect::new(-8.0, 44.0, 30.0, 30.0), 6.0);
            ctx.backdrop(&corner, &[Effect::Brightness(0.8), Effect::Blur(6.0)])
                .unwrap();
        };
        let mut cpu = CpuRasterizer::with_size((w, h));
        cpu.init(RenderSurface::Cpu, SurfaceInfo::with_size((w, h), 1.0))
            .unwrap();
        draw(&mut *cpu.begin_frame().unwrap());
        cpu.end_frame().unwrap();
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (w, h), 1.0).unwrap();
        draw(&mut *gpu.begin_frame().unwrap());
        assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
        let missing = gpu.last_frame_missing();
        assert!(missing.is_empty(), "frost left the gpu: {missing:?}");
        let (want, got) = (
            cpu.frame_output().expect("cpu"),
            gpu.frame_output().expect("gpu"),
        );
        let channel = |v: u32, shift: u32| ((v >> shift) & 0xFF) as i32;
        let worst = got
            .words()
            .iter()
            .zip(want.words())
            .map(|(&g, &c)| {
                [16, 8, 0]
                    .iter()
                    .map(|&s| (channel(g, s) - channel(c, s)).abs())
                    .max()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        assert!(worst <= 12, "gpu and cpu frost differ by {worst} of 255");
        let middle = want.words()[(32 * w + 48) as usize];
        assert!(
            channel(middle, 16) < 200 && channel(middle, 0) < 200,
            "the stripes under the glass are blurred together: {middle:08x}"
        );
    }
}
