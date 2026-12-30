//! Presenting a frame: uploading its instances, running its passes, and showing it.

use super::super::pipelines::{GradientInstance, ImageInstance, Pipelines, TextInstance};
use super::backdrop::BackdropTargets;
use super::record::FrameBuffers;
use super::{as_bytes, gpu_err, reset_vec};
use std::mem::size_of_val;
use std::sync::atomic::Ordering;

use aurea_foundation::{AureaError, AureaResult};
use zengpu::hal::{
    Acquire, ColorAttachment, LoadOp, RenderPassDesc, Scalar, Viewport, ViewportScissor,
};
use zengpu::hal::{Frame, GraphicsDevice, RenderCommands, Surface, TargetHandle};

use super::ZenGpuBackend;
use super::target::Target;
use super::tiles::TILE_BIT;
use super::yuv::YUV_BIT;
use crate::gpu::backend::Gpu2dBackend;
use crate::gpu::batch::{DrawRef, RectInstance, ShapeInstance};
use crate::gpu::{FramePlan, PixelFormat};
use crate::renderer::FrameOutcome;
use zengpu::native::NativeOffscreenTarget;

/// A CPU frame shown through a texture slot, reused while its size and format hold.
pub(super) struct CpuFrame {
    pub(super) slot: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: PixelFormat,
}

/// Texture sizes are rounded up to this many pixels, so a live resize reallocates once per block
/// and not once per frame. Draws keep the real size: viewport, scissor and the copy's uv.
const BLOCK: u32 = 64;

/// `size` rounded up to whole blocks.
pub(super) fn padded((w, h): (u32, u32)) -> (u32, u32) {
    (
        w.max(1).next_multiple_of(BLOCK),
        h.max(1).next_multiple_of(BLOCK),
    )
}

impl ZenGpuBackend {
    /// The pipelines `plan` draws with, made as needed: also the box pipeline when the frame is
    /// kept and copied out, and the clip mask one for path clips.
    fn frame_pipelines(&self, plan: &FramePlan, keep_scene: bool) -> AureaResult<Pipelines> {
        let device = self.context.device();
        let format = self.pipelines.format;
        let mut pipelines = self
            .pipelines
            .pipelines
            .lock()
            .map_err(|_| AureaError::RenderingFailed)?;
        pipelines
            .ensure(device, format, &plan.order)
            .map_err(gpu_err)?;
        let blends = !plan.blends.is_empty();
        if keep_scene || blends {
            // copies run the box pipeline
            pipelines
                .ensure(device, format, &[DrawRef::Backdrop(0)])
                .map_err(gpu_err)?;
        }
        if blends {
            pipelines
                .ensure_composite(device, format)
                .map_err(gpu_err)?;
        }
        if plan.images.iter().any(|i| i.slot & TILE_BIT != 0) {
            pipelines
                .ensure_image_array(device, format)
                .map_err(gpu_err)?;
        }
        if plan.images.iter().any(|i| i.slot & YUV_BIT != 0) {
            pipelines
                .ensure_image_yuv(device, format)
                .map_err(gpu_err)?;
        }
        if plan.path_clips.iter().any(Option::is_some) {
            pipelines.ensure_clip_mask(device).map_err(gpu_err)?;
        }
        Ok(*pipelines)
    }

    /// The texture a window keeps its frame in while `keep` holds, made or resized as needed,
    /// as the scene target to draw to. Without `keep`, a window lets it go.
    fn keep_scene(
        &mut self,
        keep: bool,
        window: bool,
        size: (u32, u32),
    ) -> AureaResult<Option<(TargetHandle, bool, Option<u32>)>> {
        if !keep {
            if window {
                self.kept = None;
                self.kept_valid = false;
            }
            return Ok(None);
        }
        let device = self.context.device();
        let format = self.pipelines.format;
        // padded, so a live resize keeps the texture inside a block
        let alloc = padded(size);
        let fits = self
            .kept
            .as_ref()
            .is_some_and(|(t, _)| t.extent() == alloc && t.format() == format);
        if self.kept_size != size {
            self.kept_valid = false;
            self.kept_size = size;
        }
        if !fits {
            self.kept = None;
            self.kept_valid = false;
            let kept =
                NativeOffscreenTarget::new(device, format, alloc.0, alloc.1).map_err(gpu_err)?;
            let slot = device
                .bind_texture(kept.texture_handle(), self.sampler)
                .ok_or(AureaError::RenderingFailed)?;
            self.kept = Some((kept, slot));
        }
        Ok(self
            .kept
            .as_ref()
            .map(|(kept, slot)| (kept.target_handle(), true, Some(*slot))))
    }

    /// Makes the backdrop targets a frame needs, and returns the size of the texture its scene is
    /// in, which sampling divides pixel positions by: the kept frame's or the targets', padded for
    /// a window. Else the viewport's.
    fn scene_extent(
        &mut self,
        plan: &FramePlan,
        window: bool,
        keep_scene: bool,
    ) -> AureaResult<(f32, f32)> {
        let size = (plan.viewport_width, plan.viewport_height);
        let layers = !plan.backdrops.is_empty() || !plan.blends.is_empty();
        if layers {
            let format = self.pipelines.format;
            if !self
                .backdrop_targets
                .as_ref()
                .is_some_and(|t| t.fits(format, size, window))
            {
                self.backdrop_targets = None;
                self.backdrop_targets = Some(BackdropTargets::new(
                    self.context.device(),
                    self.sampler,
                    format,
                    size,
                    window,
                )?);
            }
        }
        let (tw, th) = match (&self.kept, &self.backdrop_targets) {
            (Some((kept, _)), _) if keep_scene => kept.extent(),
            (_, Some(targets)) if layers => targets.extent(),
            _ => size,
        };
        Ok((tw as f32, th as f32))
    }

    pub(super) fn draw_frame(
        &mut self,
        plan: &FramePlan,
        rects: &[RectInstance],
        shapes: &[ShapeInstance],
    ) -> AureaResult<FrameOutcome> {
        self.draw_runs.store(0, Ordering::Relaxed);
        // a present does not flush the frame's queued uploads
        self.context.flush_uploads().map_err(gpu_err)?;
        let window = matches!(self.target, Target::Window(_));
        // a window keeps its frame in a texture while partial redraws are coming
        let keep_scene = window && plan.keep && plan.backdrops.is_empty() && plan.blends.is_empty();
        if !plan.damage.is_empty() && !self.kept_frame(plan.viewport_width, plan.viewport_height) {
            return Err(AureaError::RenderingFailed);
        }
        let kept_scene = self.keep_scene(
            keep_scene,
            window,
            (plan.viewport_width, plan.viewport_height),
        )?;
        let pipelines = self.frame_pipelines(plan, keep_scene)?;

        let vw = plan.viewport_width as f32;
        let vh = plan.viewport_height as f32;
        let (tw, th) = self.scene_extent(plan, window, keep_scene)?;
        let device = self.context.device();
        self.clip_masks
            .prepare(device, plan, pipelines.clip_mask)
            .map_err(gpu_err)?;

        reset_vec(&mut self.gradient_instances, plan.gradients.len());
        self.gradient_instances
            .extend(plan.gradients.iter().map(|g| {
                let cover = g.cover.and_then(|i| plan.texts.get(i as usize));
                GradientInstance {
                    rect: g.rect,
                    across: g.across,
                    down: g.down,
                    args: g.args,
                    uv: cover.map_or([0.0; 4], |mask| mask.uv),
                    slot: g.slot,
                    cover: cover.map_or(g.slot, |mask| mask.slot),
                    _pad: [0; 2],
                }
            }));
        reset_vec(&mut self.image_instances, plan.images.len());
        self.image_instances.extend(plan.images.iter().map(|i| {
            // a tile draws from its array's slot, at its layer
            let tile = (i.slot & TILE_BIT != 0)
                .then(|| self.tiles.find(i.slot))
                .flatten();
            ImageInstance {
                rect: i.rect,
                uv: i.uv,
                tint: i.tint,
                sampling: i.sampling,
                affine: i.affine,
                slot: tile.map_or(i.slot & !YUV_BIT, |(slot, _)| slot),
                layer: tile.map_or(0.0, |(_, layer)| layer as f32),
                kind: i.slot & (TILE_BIT | YUV_BIT),
                _pad: 0,
            }
        }));
        // A backdrop's result is drawn as an image over its bounds, after the plan's images.
        self.backdrop_base =
            u32::try_from(plan.images.len()).map_err(|_| AureaError::RenderingFailed)?;
        self.image_instances.extend(plan.backdrops.iter().map(|b| {
            let r = b.bounds;
            ImageInstance {
                rect: [r.x, r.y, r.width, r.height],
                uv: [
                    r.x / tw,
                    r.y / th,
                    (r.x + r.width) / tw,
                    (r.y + r.height) / th,
                ],
                tint: [1.0; 4],
                sampling: [tw, th, 1.0, 0.0],
                // the blur's result is on the target's format, so sampling it already decodes
                affine: [0.0, 0.0, 1.0, 0.0],
                slot: 0,
                layer: 0.0,
                kind: 0,
                _pad: 0,
            }
        }));
        reset_vec(&mut self.text_instances, plan.texts.len());
        self.text_instances
            .extend(plan.texts.iter().map(|t| TextInstance {
                rect: t.rect,
                color: t.color,
                uv: t.uv,
                slot: t.slot,
                mono: f32::from(u8::from(t.mono)),
                _pad: [0; 2],
            }));

        self.rect_buf
            .prepare(device, size_of_val(rects))
            .map_err(gpu_err)?;
        self.shape_buf
            .prepare(device, size_of_val(shapes))
            .map_err(gpu_err)?;
        self.gradient_buf
            .prepare(device, size_of_val(self.gradient_instances.as_slice()))
            .map_err(gpu_err)?;
        self.image_buf
            .prepare(device, size_of_val(self.image_instances.as_slice()))
            .map_err(gpu_err)?;
        self.text_buf
            .prepare(device, size_of_val(self.text_instances.as_slice()))
            .map_err(gpu_err)?;
        let mut cmd = device.create_command_list().map_err(gpu_err)?;

        let rect_handle = self
            .rect_buf
            .upload(device, as_bytes(rects))
            .map_err(gpu_err)?;
        let shape_handle = self
            .shape_buf
            .upload(device, as_bytes(shapes))
            .map_err(gpu_err)?;
        let gradient_handle = self
            .gradient_buf
            .upload(device, as_bytes(&self.gradient_instances))
            .map_err(gpu_err)?;
        let image_handle = self
            .image_buf
            .upload(device, as_bytes(&self.image_instances))
            .map_err(gpu_err)?;
        let text_handle = self
            .text_buf
            .upload(device, as_bytes(&self.text_instances))
            .map_err(gpu_err)?;

        let linear = self.pipelines.linear();
        // an sRGB target takes its clear colour in linear light
        let channel = |v: u8| {
            let c = f32::from(v) / 255.0;
            match linear {
                false => c,
                true if c <= 0.04045 => c / 12.92,
                true => ((c + 0.055) / 1.055).powf(2.4),
            }
        };
        // the target holds premultiplied colour, which is what the blend state's source-alpha
        // factor leaves over a premultiplied destination; readback undoes it
        let mut load = match plan.clear {
            Some(c) => {
                let a = f32::from(c.a) / 255.0;
                LoadOp::Clear([channel(c.r) * a, channel(c.g) * a, channel(c.b) * a, a])
            }
            None => LoadOp::Load,
        };
        let buffers = FrameBuffers {
            rect: rect_handle,
            shape: shape_handle,
            gradient: gradient_handle,
            image: image_handle,
            text: text_handle,
        };
        let viewport = ViewportScissor {
            viewport: Viewport {
                x: 0.0,
                y: 0.0,
                width: vw,
                height: vh,
                min_depth: 0.0,
                max_depth: 1.0,
            },
            scissor: None,
        };

        // Backdrops read what is under them, so the scene goes to a texture: the pass ends at
        // each one, its blur runs, and the pass goes on with its result drawn in.
        // all that can fail runs before the swap image is taken
        let mut scene = kept_scene;
        if !plan.backdrops.is_empty() || !plan.blends.is_empty() {
            let targets = self
                .backdrop_targets
                .as_ref()
                .ok_or(AureaError::RenderingFailed)?;
            scene = Some(match (&targets.scene, &self.target) {
                (Some((t, slot)), _) => (t.target_handle(), true, Some(*slot)),
                (None, Target::Offscreen(offscreen)) => {
                    let slot = device
                        .bind_texture(offscreen.target.texture_handle(), self.sampler)
                        .ok_or(AureaError::RenderingFailed)?;
                    (offscreen.target.target_handle(), true, Some(slot))
                }
                (None, Target::Window(_)) => return Err(AureaError::RenderingFailed),
            });
        }
        let frame = match &self.target {
            Target::Window(surface) => match surface.acquire().map_err(gpu_err)? {
                Acquire::Frame(f) => Some(f),
                Acquire::Skip => return Ok(FrameOutcome::Retry),
            },
            Target::Offscreen(_) => None,
        };
        let (scene_target, scene_after, scene_slot) = match (scene, &frame, &self.target) {
            (Some(scene), ..) => scene,
            (None, Some(frame), _) => (frame.target(), false, None),
            (None, None, Target::Offscreen(offscreen)) => {
                (offscreen.target.target_handle(), true, None)
            }
            (None, None, Target::Window(_)) => return Ok(FrameOutcome::Retry),
        };
        let box_blur = pipelines.box_blur;
        let ping = self.backdrop_targets.as_ref().map(BackdropTargets::ping);
        self.backdrop_slots.clear();

        // The scene pass ends at each backdrop, which blurs what is under it, and at each item
        // with a blend mode, which is drawn apart and blended onto what is under it.
        let mut stops: Vec<(usize, Option<usize>)> = plan
            .order
            .iter()
            .enumerate()
            .filter(|(_, d)| matches!(d, DrawRef::Backdrop(_)))
            .map(|(i, _)| (i, None))
            .chain(
                plan.blends
                    .iter()
                    .enumerate()
                    .map(|(k, run)| (run.start as usize, Some(k))),
            )
            .collect();
        stops.sort_unstable_by_key(|&(i, _)| i);
        stops.push((plan.order.len(), None));
        let mut start = 0;
        for (stop, blend) in stops {
            let stop = stop.max(start);
            cmd.begin_render_pass(&RenderPassDesc {
                color: &[ColorAttachment {
                    target: scene_target,
                    load,
                    store: true,
                    sample_after: scene_after,
                }],
                depth: None,
            });
            cmd.set_viewport_scissor(viewport);
            // a partial frame draws once inside each region it redraws
            let regions = plan.damage.as_slice();
            for damage in regions
                .iter()
                .copied()
                .map(Some)
                .chain(regions.is_empty().then_some(None))
            {
                self.record_ordered_draws(
                    &mut cmd,
                    start..stop,
                    &plan.order,
                    &plan.clips,
                    damage,
                    (vw, vh),
                    &buffers,
                    pipelines,
                )?;
            }
            cmd.end_render_pass();
            load = LoadOp::Load;
            start = stop;
            if let Some(k) = blend {
                let (Some(copy), Some(composite), Some(ping), Some(under), Some(run)) = (
                    box_blur,
                    pipelines.composite,
                    ping,
                    scene_slot,
                    plan.blends.get(k),
                ) else {
                    return Err(AureaError::RenderingFailed);
                };
                self.record_blend(
                    &mut cmd,
                    run,
                    plan,
                    (scene_target, scene_after, under),
                    ping,
                    (copy, composite),
                    &buffers,
                    pipelines,
                    (tw, th),
                    linear,
                )?;
                start = start.max(run.end as usize);
                continue;
            }
            if let Some(DrawRef::Backdrop(j)) = plan.order.get(stop) {
                let (Some(pipeline), Some(ping), Some(src), Some(draw)) =
                    (box_blur, ping, scene_slot, plan.backdrops.get(*j as usize))
                else {
                    return Err(AureaError::RenderingFailed);
                };
                let clip = plan.clips.get(stop).copied().flatten();
                let slot = Self::record_backdrop(
                    &mut cmd,
                    pipeline,
                    draw,
                    clip,
                    src,
                    ping,
                    (vw, vh),
                    (tw, th),
                    linear,
                );
                self.backdrop_slots.push(slot);
            }
        }
        // A window's scene went to a texture, so copy it onto the frame.
        if let (Some(frame), Some(slot), Some(pipeline)) = (&frame, scene_slot, box_blur)
            && scene_target != frame.target()
        {
            // covers the whole frame, so nothing of the drawable is read
            cmd.begin_render_pass(&RenderPassDesc {
                color: &[ColorAttachment {
                    target: frame.target(),
                    load: LoadOp::DontCare,
                    store: true,
                    sample_after: false,
                }],
                depth: None,
            });
            cmd.set_viewport_scissor(viewport);
            let scalars: Vec<Scalar> = [tw, th, 0.0, 0.0, vw, vh, 1.0, 0.0]
                .into_iter()
                .map(Scalar::F32)
                .chain([Scalar::U32(0), Scalar::U32(0)])
                .chain([0.0; 12].into_iter().map(Scalar::F32))
                .chain([Scalar::U32(u32::from(linear))])
                .collect();
            Self::draw_run(&mut cmd, pipeline, None, &scalars, &[slot], 0, 1);
            cmd.end_render_pass();
        }
        match (&mut self.target, frame) {
            (Target::Window(surface), Some(frame)) => {
                if let Err(e) = surface.present(frame, cmd) {
                    // the scene texture may hold a half-drawn frame
                    self.kept_valid = false;
                    return Err(gpu_err(e));
                }
            }
            (Target::Offscreen(offscreen), _) => {
                let device = self.context.device();
                device.submit_and_wait(cmd).map_err(gpu_err)?;
                offscreen.read_back(device, &plan.damage)?;
            }
            (Target::Window(_), None) => return Ok(FrameOutcome::Retry),
        }
        self.kept_valid = !window || keep_scene;
        Ok(FrameOutcome::Presented)
    }
}

#[cfg(test)]
mod tests {

    use super::super::{ZenGpuContext, ZenGpuRenderer};
    use crate::cpu::CpuRasterizer;
    use crate::effect::{BackdropFilter, BackdropPixels, Effect};
    use crate::renderer::FrameOutcome;
    use crate::renderer::{DrawingContext, Renderer};
    use crate::surface::{Surface as RenderSurface, SurfaceInfo};
    use crate::types::Image;
    use aurea_raster::geometry::path::Path;
    use aurea_raster::geometry::path::PathCommand;
    use aurea_raster::geometry::point::Point;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::BlendMode;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::PaintStyle;
    use aurea_raster::paint::color::Color;
    use aurea_raster::paint::gradient::{GradientStop, RadialGradient};
    use std::sync::Arc;

    #[test]
    fn shadows_match_the_cpu() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let (w, h) = (48, 40);
        let draw = |ctx: &mut dyn DrawingContext| {
            ctx.clear(Color::rgb(255, 255, 255)).unwrap();
            ctx.draw_shadow(
                Rect::new(12.0, 10.0, 24.0, 18.0),
                5.0,
                3.0,
                Color::rgba(0, 0, 0, 200),
            )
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

        let (want, got) = (
            cpu.frame_output().expect("cpu"),
            gpu.frame_output().expect("gpu"),
        );
        // both blend in linear light; the erf fit and 8-bit coverage leave a few levels
        let worst = got
            .words()
            .iter()
            .zip(want.words())
            .map(|(&g, &c)| (g & 0xFF).abs_diff(c & 0xFF))
            .max()
            .unwrap_or(0);
        assert!(worst <= 8, "gpu and cpu shadows differ by {worst}");
        let middle = got.words()[(19 * w + 24) as usize] & 0xFF;
        // black at alpha 200 over white is 128 in linear light
        assert!(middle < 160, "no shadow under the middle: {middle}");
    }

    #[test]
    fn stretched_and_reflected_shapes_match_the_cpu() {
        let Some(worst) = worst_against_cpu(64, 48, |ctx| {
            ctx.clear(Color::rgb(255, 255, 255)).unwrap();
            let stops = [
                GradientStop::new(0.0, Color::rgb(255, 0, 0)),
                GradientStop::new(1.0, Color::rgb(0, 0, 255)),
            ];
            ctx.save().unwrap();
            ctx.scale(2.0, 1.0).unwrap();
            ctx.draw_circle(Point::new(8.0, 12.0), 8.0, &Paint::new())
                .unwrap();
            ctx.draw_shadow(
                Rect::new(18.0, 4.0, 10.0, 10.0),
                3.0,
                3.0,
                Color::rgb(0, 0, 0),
            )
            .unwrap();
            ctx.draw_rect(
                Rect::new(0.0, 28.0, 16.0, 16.0),
                &Paint::new()
                    .brush(RadialGradient::new(Point::new(8.0, 36.0), 8.0).with_stops(&stops)),
            )
            .unwrap();
            ctx.restore().unwrap();
            ctx.save().unwrap();
            ctx.translate(64.0, 0.0).unwrap();
            ctx.scale(-1.0, 1.0).unwrap();
            ctx.draw_columns(34.0, 5.0, &[(2.0, 20.0), (8.0, 40.0)], Color::rgb(0, 0, 0))
                .unwrap();
            ctx.restore().unwrap();
        }) else {
            return;
        };
        assert!(worst <= 8, "gpu and cpu differ by {worst}");
    }

    /// The largest channel difference between `draw` on the GPU and on the CPU, or `None`
    /// without a GPU.
    fn worst_against_cpu(w: u32, h: u32, draw: impl Fn(&mut dyn DrawingContext)) -> Option<u32> {
        let context = ZenGpuContext::new().ok()?;
        let mut cpu = CpuRasterizer::with_size((w, h));
        cpu.init(RenderSurface::Cpu, SurfaceInfo::with_size((w, h), 1.0))
            .unwrap();
        draw(&mut *cpu.begin_frame().unwrap());
        cpu.end_frame().unwrap();
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (w, h), 1.0).unwrap();
        draw(&mut *gpu.begin_frame().unwrap());
        assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
        assert!(
            gpu.last_frame_missing().is_empty(),
            "drawn on the gpu, not the cpu"
        );
        let (want, got) = (
            cpu.frame_output().expect("cpu"),
            gpu.frame_output().expect("gpu"),
        );
        let channel = |a: u32, b: u32, k: u32| ((a >> k) & 0xFF).abs_diff((b >> k) & 0xFF);
        got.words()
            .iter()
            .zip(want.words())
            .map(|(&g, &c)| {
                channel(g, c, 0)
                    .max(channel(g, c, 8))
                    .max(channel(g, c, 16))
            })
            .max()
    }

    #[test]
    fn square_corners_cover_what_the_cpu_covers() {
        // corners off the pixel grid, where distance to the corner is not the area covered
        let Some(worst) = worst_against_cpu(40, 32, |ctx| {
            ctx.clear(Color::rgb(255, 255, 255)).unwrap();
            ctx.draw_rect(
                Rect::new(2.5, 2.25, 12.0, 10.0),
                &Paint::new().color(Color::rgb(0, 0, 0)),
            )
            .unwrap();
            let line = Paint::new()
                .color(Color::rgb(0, 0, 0))
                .style(PaintStyle::Stroke)
                .stroke_width(1.0);
            ctx.draw_rect(Rect::new(20.0, 4.0, 14.0, 20.0), &line)
                .unwrap();
        }) else {
            return;
        };
        assert!(worst <= 2, "gpu and cpu corners differ by {worst}");
    }

    #[test]
    fn a_frame_redrawn_over_its_damage_matches_one_drawn_whole() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let (w, h) = (96, 64);
        let scene = |ctx: &mut dyn DrawingContext, x: f32| {
            ctx.clear(Color::rgb(240, 240, 244)).unwrap();
            let paint = |r, g, b| Paint::new().color(Color::rgba(r, g, b, 200));
            ctx.draw_round_rect(Rect::new(4.0, 4.0, 60.0, 30.0), 6.0, &paint(40, 90, 200))
                .unwrap();
            // the one item that moves, under and over others
            ctx.draw_circle(Point::new(x, 30.0), 9.5, &paint(220, 60, 40))
                .unwrap();
            ctx.draw_rect(Rect::new(30.0, 24.0, 50.0, 20.0), &paint(30, 160, 90))
                .unwrap();
            ctx.draw_text("ab", Point::new(6.0, 58.0), &paint(0, 0, 0))
                .unwrap();
            // a second change, far from the first
            let shade = if x > 25.0 { 30 } else { 230 };
            ctx.draw_rect(Rect::new(84.0, 52.0, 8.0, 8.0), &paint(shade, shade, 0))
                .unwrap();
        };
        let mut kept = ZenGpuRenderer::offscreen(Arc::clone(&context), (w, h), 1.0).unwrap();
        scene(&mut *kept.begin_frame().unwrap(), 20.0);
        kept.end_frame().unwrap();
        scene(&mut *kept.begin_frame().unwrap(), 27.5);
        assert_eq!(kept.end_frame().unwrap(), FrameOutcome::Presented);
        let mut whole = ZenGpuRenderer::offscreen(context, (w, h), 1.0).unwrap();
        scene(&mut *whole.begin_frame().unwrap(), 27.5);
        whole.end_frame().unwrap();
        let (a, b) = (
            kept.frame_output().expect("kept"),
            whole.frame_output().expect("whole"),
        );
        let channel = |p: u32, q: u32, k: u32| ((p >> k) & 0xFF).abs_diff((q >> k) & 0xFF);
        let worst = a
            .words()
            .iter()
            .zip(b.words())
            .map(|(&p, &q)| {
                channel(p, q, 0)
                    .max(channel(p, q, 8))
                    .max(channel(p, q, 16))
            })
            .max()
            .unwrap_or(0);
        // 1: the redrawn clear is a drawn rect, the whole one a load op, each rounding once
        assert!(worst <= 1, "partial and whole frames differ by {worst}");
    }

    #[test]
    fn every_blend_mode_matches_the_cpu() {
        use aurea_raster::paint::gradient::LinearGradient;
        const MODES: [BlendMode; 11] = [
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
        let mut worst = Vec::new();
        for mode in MODES {
            // a translucent, antialiased item over every shade of a gradient
            let draw = |ctx: &mut dyn DrawingContext| {
                ctx.clear(Color::rgb(255, 255, 255)).unwrap();
                let gradient = LinearGradient::new(Point::new(0.0, 0.0), Point::new(64.0, 0.0))
                    .stop(0.0, Color::rgb(10, 200, 90))
                    .stop(1.0, Color::rgb(240, 30, 160));
                ctx.draw_rect(
                    Rect::new(0.0, 0.0, 64.0, 40.0),
                    &Paint::new().brush(gradient.clone()),
                )
                .unwrap();
                ctx.save().unwrap();
                ctx.set_blend_mode(mode).unwrap();
                ctx.draw_circle(
                    Point::new(30.5, 20.0),
                    16.3,
                    &Paint::new().color(Color::rgba(120, 90, 230, 190)),
                )
                .unwrap();
                ctx.restore().unwrap();
            };
            let Some(w) = worst_against_cpu(64, 40, draw) else {
                return;
            };
            worst.push((mode, w));
        }
        // 3: the CPU mixes 8 bit integers; the GPU mixes floats, from a layer that holds the item
        // premultiplied in 8 bits
        assert!(worst.iter().all(|&(_, w)| w <= 3), "{worst:?}");
    }

    #[test]
    fn images_and_half_pixel_clips_match_the_cpu() {
        // translucent texels next to opaque ones filter premultiplied, a region's edge texels
        // don't bleed in its neighbours, and a clip on a half pixel snaps the same way
        let Some(worst) = worst_against_cpu(64, 48, |ctx| {
            ctx.clear(Color::rgb(0, 0, 0)).unwrap();
            let mut texels = Vec::new();
            for i in 0..16u8 {
                let alpha = if i % 2 == 0 { 255 } else { 40 };
                texels.extend_from_slice(&[230, 30 * (i % 4), 200, alpha]);
            }
            let image = Image::new((4, 4), texels);
            ctx.draw_image_region(
                &image,
                Rect::new(1.0, 1.0, 2.0, 2.0),
                Rect::new(2.0, 2.0, 28.0, 28.0),
            )
            .unwrap();
            ctx.save().unwrap();
            ctx.clip_rect(Rect::new(36.5, 4.5, 20.0, 30.0)).unwrap();
            ctx.draw_rect(
                Rect::new(32.0, 0.0, 32.0, 48.0),
                &Paint::new().color(Color::rgb(255, 255, 255)),
            )
            .unwrap();
            ctx.restore().unwrap();
        }) else {
            return;
        };
        assert!(worst <= 3, "gpu and cpu differ by {worst}");
    }

    #[test]
    #[allow(clippy::cognitive_complexity)] // Verify pixels and storage across fallback and trimming.
    fn a_cpu_frame_reuses_its_texture_and_keeps_its_colours() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let mut gpu = ZenGpuRenderer::offscreen(Arc::new(context), (64, 48), 1.0).unwrap();
        let triangle = {
            let mut path = Path::new();
            path.commands.extend([
                PathCommand::MoveTo(Point::new(0.0, 0.0)),
                PathCommand::LineTo(Point::new(80.0, 0.0)),
                PathCommand::LineTo(Point::new(0.0, 40.0)),
                PathCommand::Close,
            ]);
            path
        };
        // An app's own backdrop filter only runs on the CPU, so the frame goes there.
        #[derive(Debug)]
        struct Keep;
        impl BackdropFilter for Keep {
            fn filter(&self, _: &mut BackdropPixels<'_>) {}
        }
        let corner = Path::rounded_rect(Rect::new(60.0, 44.0, 2.0, 2.0), 0.0);
        let frame = |gpu: &mut ZenGpuRenderer, x: f32| {
            {
                let mut ctx = gpu.begin_frame().unwrap();
                ctx.clear(Color::rgb(255, 255, 255)).unwrap();
                ctx.backdrop(&corner, &[Effect::Custom(Arc::new(Keep))])
                    .unwrap();
                ctx.clip_path(&triangle).unwrap();
                ctx.set_blend_mode(BlendMode::Multiply).unwrap();
                ctx.draw_rect(
                    Rect::new(x, 0.0, 40.0, 40.0),
                    &Paint::new().color(Color::rgb(200, 60, 40)),
                )
                .unwrap();
            }
            gpu.end_frame().unwrap()
        };
        let centre =
            |gpu: &ZenGpuRenderer| gpu.frame_output().expect("pixels").words()[20 * 64 + 23];
        assert_eq!(frame(&mut gpu, 3.0), FrameOutcome::Presented);
        let slot = gpu.backend().cpu_frame.as_ref().expect("cpu frame").slot;
        assert_eq!(centre(&gpu), 0xFFC8_3C28);
        assert_eq!(frame(&mut gpu, 3.0), FrameOutcome::Unchanged);
        assert_eq!(frame(&mut gpu, 5.0), FrameOutcome::Presented);
        assert_eq!(
            gpu.backend().cpu_frame.as_ref().expect("cpu frame").slot,
            slot
        );
        assert_eq!(gpu.backend().slot_textures.len(), 1);
        assert_eq!(centre(&gpu), 0xFFC8_3C28);
        let shown = gpu.frame_output().expect("shown").words().to_vec();
        gpu.trim_memory();
        assert!(gpu.backend().cpu_frame.is_none());
        assert!(gpu.backend().slot_textures.is_empty());
        assert_eq!(gpu.backend().image_buf.reserved_bytes(), 0);
        assert_eq!(gpu.frame_output().expect("kept frame").words(), shown);
        assert_eq!(frame(&mut gpu, 5.0), FrameOutcome::Unchanged);
        assert_eq!(frame(&mut gpu, 7.0), FrameOutcome::Presented);
        assert!(gpu.backend().cpu_frame.is_some());
        assert_eq!(centre(&gpu), 0xFFC8_3C28);
    }
}
