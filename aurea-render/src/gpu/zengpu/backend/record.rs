//! Recording a frame: its draws in painter order, one pipeline run per stretch that shares a kind.

use super::backdrop::{backdrop_passes, backdrop_region};
use std::mem::discriminant;
use std::ops::Range;
use std::sync::atomic::Ordering;
use zengpu::hal::RenderCommands;
use zengpu::hal::{Bindings, TargetHandle};

use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::geometry::rect::Rect;
use mantissa::{ceil, floor};
use zengpu::hal::{
    BufferHandle, ColorAttachment, LoadOp, PipelineHandle, Rect as HalRect, RenderPassDesc, Scalar,
    Viewport, ViewportScissor,
};
use zengpu::native::NativeCommandList;

use super::super::pipelines::Pipelines;
use super::ZenGpuBackend;
use super::tiles::TILE_BIT;
use super::yuv::YUV_BIT;
use crate::gpu::FramePlan;
use crate::gpu::batch::{BackdropDraw, BlendRun, DrawRef};
use aurea_raster::paint::BlendMode;

pub(super) struct FrameBuffers {
    pub(super) rect: Option<BufferHandle>,
    pub(super) shape: Option<BufferHandle>,
    pub(super) gradient: Option<BufferHandle>,
    pub(super) image: Option<BufferHandle>,
    pub(super) text: Option<BufferHandle>,
}

fn coalesce_run(
    order: &[DrawRef],
    clips: &[Option<Rect>],
    i: usize,
    mut keep: impl FnMut(&DrawRef, u32) -> bool,
) -> u32 {
    let clip = clips.get(i).copied().flatten();
    let mut count = 1u32;
    while order
        .get(i + count as usize)
        .is_some_and(|r| keep(r, count))
        && clips.get(i + count as usize).copied().flatten() == clip
    {
        count += 1;
    }
    count
}

/// The index a draw refers to in its kind's instance array.
fn draw_index(draw: DrawRef) -> u32 {
    match draw {
        DrawRef::Rect(i)
        | DrawRef::Shape(i)
        | DrawRef::Gradient(i)
        | DrawRef::Image(i)
        | DrawRef::Text(i)
        | DrawRef::Backdrop(i) => i,
    }
}

/// Whether `next` is the draw `n` places after `first`, of the same kind.
fn is_next_draw(first: DrawRef, next: DrawRef, n: u32) -> bool {
    discriminant(&first) == discriminant(&next) && draw_index(next) == draw_index(first) + n
}

impl ZenGpuBackend {
    /// The mask's slot of a gradient, 0 for any other draw.
    fn cover_slot(&self, draw: DrawRef) -> u32 {
        match draw {
            DrawRef::Gradient(i) => self
                .gradient_instances
                .get(i as usize)
                .map_or(0, |g| g.cover),
            _ => 0,
        }
    }

    /// The slot an image samples, with [`TILE_BIT`] set for the array table's and [`YUV_BIT`] for
    /// a YUV picture's.
    fn image_slot(&self, idx: u32) -> u32 {
        self.image_instances
            .get(idx as usize)
            .map_or(0, |i| i.slot | i.kind)
    }

    fn text_slot(&self, idx: u32) -> u32 {
        self.text_instances.get(idx as usize).map_or(0, |t| t.slot)
    }

    pub(super) fn draw_run(
        cmd: &mut NativeCommandList,
        pipeline: PipelineHandle,
        buffer: Option<BufferHandle>,
        scalars: &[Scalar],
        textures: &[u32],
        start: u32,
        count: u32,
    ) {
        cmd.set_pipeline(pipeline);
        if let Some(buf) = buffer {
            cmd.set_vertex_buffer(0, buf, 0);
        }
        cmd.bind(Bindings {
            scalars,
            textures,
            ..Default::default()
        });
        cmd.draw(0..6, start..start + count);
    }

    fn set_scissor(cmd: &mut NativeCommandList, viewport: (f32, f32), clip: Option<Rect>) {
        let (vw, vh) = viewport;
        // Edges snap to the nearest pixel edge, halves up, as the CPU's clip box.
        let scissor = clip.map(|c| {
            let x = floor(c.x + 0.5).clamp(0.0, vw);
            let y = floor(c.y + 0.5).clamp(0.0, vh);
            HalRect {
                x,
                y,
                width: (floor(c.x + c.width + 0.5).clamp(0.0, vw) - x).max(0.0),
                height: (floor(c.y + c.height + 0.5).clamp(0.0, vh) - y).max(0.0),
            }
        });
        cmd.set_viewport_scissor(ViewportScissor {
            viewport: Viewport {
                x: 0.0,
                y: 0.0,
                width: vw,
                height: vh,
                min_depth: 0.0,
                max_depth: 1.0,
            },
            scissor,
        });
    }

    /// Records the frame's draws in painter order, one pipeline run per stretch of draws that
    /// share a kind, texture slot, clip and clip mask.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_ordered_draws(
        &self,
        cmd: &mut NativeCommandList,
        range: Range<usize>,
        order: &[DrawRef],
        clips: &[Option<Rect>],
        damage: Option<Rect>,
        viewport: (f32, f32),
        buffers: &FrameBuffers,
        pipelines: Pipelines,
    ) -> AureaResult<()> {
        let order = &order[..range.end];
        let mut i = range.start;
        let mut active_clip: Option<Option<Rect>> = None;
        while i < order.len() {
            let binding = self.clip_masks.bindings[i];
            let viewport_scalars = binding.scalars(viewport, self.pipelines.linear());
            // a partial frame draws only inside its damage
            let clip = match (clips.get(i).copied().flatten(), damage) {
                (clip, None) => clip,
                (None, Some(d)) => Some(d),
                (Some(c), Some(d)) => Some(intersect(c, d)),
            };
            if active_clip != Some(clip) {
                Self::set_scissor(cmd, viewport, clip);
                active_clip = Some(clip);
            }

            let first = order[i];
            let (slot, cover) = (self.draw_slot(first), self.cover_slot(first));
            let count = coalesce_run(order, clips, i, |next, n| {
                is_next_draw(first, *next, n)
                    && self.draw_slot(*next) == slot
                    && self.cover_slot(*next) == cover
                    && self.clip_masks.bindings.get(i + n as usize) == Some(&binding)
            });
            let (pipeline, buffer, width) = match first {
                DrawRef::Rect(_) => (pipelines.rect, buffers.rect, 1),
                DrawRef::Shape(_) => (pipelines.shape, buffers.shape, 1),
                DrawRef::Gradient(_) => (pipelines.gradient, buffers.gradient, 3),
                DrawRef::Image(_) if slot & TILE_BIT != 0 => {
                    (pipelines.image_array, buffers.image, 2)
                }
                DrawRef::Image(_) if slot & YUV_BIT != 0 => (pipelines.image_yuv, buffers.image, 3),
                DrawRef::Image(_) => (pipelines.image, buffers.image, 2),
                DrawRef::Text(_) => (pipelines.text, buffers.text, 2),
                DrawRef::Backdrop(_) => (pipelines.backdrop, buffers.image, 2),
            };
            let start = match first {
                DrawRef::Backdrop(j) => self.backdrop_base + j,
                _ => draw_index(first),
            };
            let pipeline = pipeline.ok_or(AureaError::RenderingFailed)?;
            self.draw_runs.fetch_add(1, Ordering::Relaxed);
            // Rects and shapes take only the clip mask; the other kinds also take their texture.
            let own = slot & !(TILE_BIT | YUV_BIT);
            let look = (slot & YUV_BIT != 0).then(|| self.yuv_looks.get(&own));
            // a gradient's mask, or a YUV picture's chroma
            let (scalars, third) = match look.flatten() {
                Some(look) => (
                    &[&viewport_scalars[..], &look.scalars()].concat()[..],
                    look.chroma,
                ),
                None => (&viewport_scalars[..], cover),
            };
            Self::draw_run(
                cmd,
                pipeline,
                buffer,
                scalars,
                &[binding.slot, own, third][..width],
                start,
                count,
            );
            i += count as usize;
        }
        Ok(())
    }

    /// The texture slot a draw samples besides the clip mask; rects and shapes have none.
    fn draw_slot(&self, draw: DrawRef) -> u32 {
        match draw {
            DrawRef::Rect(_) | DrawRef::Shape(_) => 0,
            DrawRef::Gradient(i) => self
                .gradient_instances
                .get(i as usize)
                .map_or(0, |g| g.slot),
            DrawRef::Image(i) => self.image_slot(i),
            DrawRef::Text(i) => self.text_slot(i),
            DrawRef::Backdrop(i) => self.backdrop_slots.get(i as usize).copied().unwrap_or(0),
        }
    }

    /// Records the passes of one backdrop, reading `src` and taking turns on `ping`. Returns the
    /// slot its result is in.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_backdrop(
        cmd: &mut NativeCommandList,
        pipeline: PipelineHandle,
        draw: &BackdropDraw,
        clip: Option<Rect>,
        src: u32,
        ping: [(TargetHandle, u32); 2],
        (vw, vh): (f32, f32),
        (tw, th): (f32, f32),
        srgb: bool,
    ) -> u32 {
        let Some([x0, y0, x1, y1]) = backdrop_region(draw, clip, (vw, vh)) else {
            // nothing of it shows
            return ping[0].1;
        };
        let mut src = src;
        for (k, (half, dir, colour)) in backdrop_passes(draw, (x1 - x0).max(y1 - y0))
            .into_iter()
            .enumerate()
        {
            let (target, slot) = ping[k % 2];
            cmd.begin_render_pass(&RenderPassDesc {
                color: &[ColorAttachment {
                    target,
                    load: LoadOp::Load,
                    store: true,
                    sample_after: true,
                }],
                depth: None,
            });
            Self::set_scissor(cmd, (vw, vh), Some(Rect::new(x0, y0, x1 - x0, y1 - y0)));
            let m = colour.unwrap_or([0.0; 12]);
            let scalars: Vec<Scalar> = [tw, th, x0, y0, x1, y1, dir[0], dir[1]]
                .into_iter()
                .map(Scalar::F32)
                .chain([Scalar::U32(half), Scalar::U32(u32::from(colour.is_some()))])
                .chain(m.into_iter().map(Scalar::F32))
                .chain([Scalar::U32(u32::from(srgb))])
                .collect();
            Self::draw_run(cmd, pipeline, None, &scalars, &[src], 0, 1);
            cmd.end_render_pass();
            src = slot;
        }
        src
    }
}

impl ZenGpuBackend {
    /// Draws the item of `run` alone into `ping[0]`, copies what it covers of the scene into
    /// `ping[1]`, and blends the one onto the other back into the scene with the run's mode.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_blend(
        &self,
        cmd: &mut NativeCommandList,
        run: &BlendRun,
        plan: &FramePlan,
        (scene, scene_after, scene_slot): (TargetHandle, bool, u32),
        ping: [(TargetHandle, u32); 2],
        (copy, composite): (PipelineHandle, PipelineHandle),
        buffers: &FrameBuffers,
        pipelines: Pipelines,
        (tw, th): (f32, f32),
        srgb: bool,
    ) -> AureaResult<()> {
        let (vw, vh) = (plan.viewport_width as f32, plan.viewport_height as f32);
        let (start, end) = (run.start as usize, run.end as usize);
        // the item's bounds out to whole pixels, and one more for its antialiased edge
        let b = run.bounds;
        let (x0, y0) = (floor(b.x) - 1.0, floor(b.y) - 1.0);
        let (x1, y1) = (ceil(b.x + b.width) + 1.0, ceil(b.y + b.height) + 1.0);
        let mut region = Rect::new(0.0, 0.0, vw, vh);
        for clip in [
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0)),
            plan.clips.get(start).copied().flatten(),
        ]
        .into_iter()
        .flatten()
        {
            region = intersect(region, clip);
        }
        if region.width <= 0.0 || region.height <= 0.0 {
            return Ok(());
        }
        let pass = |cmd: &mut NativeCommandList, target, load, sample_after| {
            cmd.begin_render_pass(&RenderPassDesc {
                color: &[ColorAttachment {
                    target,
                    load,
                    store: true,
                    sample_after,
                }],
                depth: None,
            });
        };
        let ((layer, layer_slot), (under, under_slot)) = (ping[0], ping[1]);
        pass(cmd, layer, LoadOp::Clear([0.0; 4]), true);
        self.record_ordered_draws(
            cmd,
            start..end,
            &plan.order,
            &plan.clips,
            Some(region),
            (vw, vh),
            buffers,
            pipelines,
        )?;
        cmd.end_render_pass();
        // what the item covers, copied, since the scene cannot be read while drawn to
        pass(cmd, under, LoadOp::Load, true);
        Self::set_scissor(cmd, (vw, vh), Some(region));
        let scalars: Vec<Scalar> = [tw, th, 0.0, 0.0, vw, vh, 1.0, 0.0]
            .into_iter()
            .map(Scalar::F32)
            .chain([Scalar::U32(0), Scalar::U32(0)])
            .chain([0.0; 12].into_iter().map(Scalar::F32))
            .chain([Scalar::U32(u32::from(srgb))])
            .collect();
        Self::draw_run(cmd, copy, None, &scalars, &[scene_slot], 0, 1);
        cmd.end_render_pass();
        pass(cmd, scene, LoadOp::Load, scene_after);
        Self::set_scissor(cmd, (vw, vh), Some(region));
        let scalars = [
            Scalar::F32(tw),
            Scalar::F32(th),
            Scalar::U32(mode_index(run.mode)),
            Scalar::U32(u32::from(srgb)),
        ];
        Self::draw_run(
            cmd,
            composite,
            None,
            &scalars,
            &[layer_slot, under_slot],
            0,
            1,
        );
        cmd.end_render_pass();
        Ok(())
    }
}

/// `mode` as the composite shader numbers it.
fn mode_index(mode: BlendMode) -> u32 {
    match mode {
        BlendMode::Normal | BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::Darken => 4,
        BlendMode::Lighten => 5,
        BlendMode::ColorDodge => 6,
        BlendMode::ColorBurn => 7,
        BlendMode::HardLight => 8,
        BlendMode::SoftLight => 9,
        BlendMode::Difference => 10,
        BlendMode::Exclusion => 11,
        _ => 1,
    }
}

/// The overlap of `a` and `b`, empty when they do not meet.
fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = (
        (a.x + a.width).min(b.x + b.width),
        (a.y + a.height).min(b.y + b.height),
    );
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::super::{ZenGpuContext, ZenGpuRenderer};
    use crate::cpu::raster::coverage;
    use crate::renderer::FrameOutcome;
    use crate::renderer::{DrawingContext, Renderer};
    use crate::types::{Image, Sampling};
    use aurea_raster::geometry::path::{Path, PathCommand};
    use aurea_raster::geometry::point::Point;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::numeric::f32_to_u32_clamped;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::color::Color;
    use std::sync::Arc;

    #[test]
    #[allow(clippy::cognitive_complexity)] // Compare all painter pipelines against the same clip oracle.
    fn native_path_clips_cover_every_painter_pipeline() {
        use crate::types::Font;
        use aurea_raster::paint::gradient::LinearGradient;
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let image = Image::new((2, 2), [210, 160, 90, 180].repeat(4));
        let texture = context.upload_image(&image, Sampling::Nearest).unwrap();
        let mut triangle = Path::new();
        triangle.commands.extend([
            PathCommand::MoveTo(Point::new(2.3, 2.1)),
            PathCommand::LineTo(Point::new(61.7, 3.4)),
            PathCommand::LineTo(Point::new(4.1, 61.2)),
            PathCommand::Close,
        ]);
        let rounded = Path::rounded_rect(Rect::new(6.0, 5.0, 49.0, 49.0), 9.0);
        let mut coverage = vec![255u8; 64 * 64];
        for path in [&triangle, &rounded] {
            let mask =
                coverage::of_path(path, &Paint::new(), Point::new(0.0, 0.0), (64, 64)).unwrap();
            for (a, &b) in coverage.iter_mut().zip(mask.iter()) {
                *a = u8::try_from((u32::from(*a) * u32::from(b) + 127) / 255).unwrap();
            }
        }
        let draw = |ctx: &mut dyn DrawingContext, kind| {
            let rect = Rect::new(0.0, 0.0, 64.0, 64.0);
            let paint = Paint::new().color(Color::rgba(210, 160, 90, 180));
            match kind {
                0 => ctx.draw_rect(rect, &paint),
                1 => ctx.draw_round_rect(Rect::new(1.0, 1.0, 61.0, 61.0), 12.0, &paint),
                2 => ctx.draw_rect(
                    rect,
                    &Paint::new().brush(
                        LinearGradient::new(Point::new(0.0, 0.0), Point::new(64.0, 0.0))
                            .stop(0.0, Color::rgb(240, 90, 40))
                            .stop(1.0, Color::rgba(60, 210, 150, 160)),
                    ),
                ),
                3 => ctx.draw_image_rect(&image, rect),
                4 => ctx.draw_texture(texture.texture(), Rect::new(0.0, 0.0, 1.0, 1.0), rect),
                _ => ctx.draw_text_with_font(
                    "MMMM",
                    Point::new(1.0, 34.0),
                    &Font::new("Segoe UI", 28.0),
                    &paint,
                ),
            }
            .unwrap();
        };
        let mut reference = ZenGpuRenderer::offscreen(Arc::clone(&context), (64, 64), 1.0).unwrap();
        let mut clipped = ZenGpuRenderer::offscreen(context, (64, 64), 1.0).unwrap();
        for kind in 0..6 {
            {
                let mut ctx = reference.begin_frame().unwrap();
                ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                draw(&mut *ctx, kind);
            }
            reference.end_frame().unwrap();
            {
                let mut ctx = clipped.begin_frame().unwrap();
                ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                ctx.save().unwrap();
                ctx.clip_path(&triangle).unwrap();
                // Clip geometry remains in device space after changing the transform again.
                ctx.translate(6.0, 5.0).unwrap();
                ctx.clip_path(&Path::rounded_rect(Rect::new(0.0, 0.0, 49.0, 49.0), 9.0))
                    .unwrap();
                ctx.translate(-6.0, -5.0).unwrap();
                draw(&mut *ctx, kind);
                ctx.restore().unwrap();
                ctx.draw_rect(
                    Rect::new(60.0, 60.0, 4.0, 4.0),
                    &Paint::new().color(Color::rgb(255, 0, 0)),
                )
                .unwrap();
            }
            assert_eq!(clipped.end_frame().unwrap(), FrameOutcome::Presented);
            assert!(
                clipped.backend().cpu_frame.is_none(),
                "kind {kind} fell back to CPU"
            );
            let (plain, got) = (
                reference.frame_output().unwrap(),
                clipped.frame_output().unwrap(),
            );
            let mut lit = 0;
            for (i, ((&plain, &got), &mask)) in plain
                .words()
                .iter()
                .zip(got.words())
                .zip(&coverage)
                .enumerate()
            {
                if i % 64 >= 60 && i / 64 >= 60 {
                    assert_eq!(got, 0xFFFF0000, "restore must remove both clips");
                    continue;
                }
                for shift in [0, 8, 16] {
                    // over black, mixed in linear light
                    let c = ((plain >> shift) & 255) as f32 / 255.0;
                    let lin = if c <= 0.04045 {
                        c / 12.92
                    } else {
                        ((c + 0.055) / 1.055).powf(2.4)
                    } * f32::from(mask)
                        / 255.0;
                    let enc = if lin <= 0.003_130_8 {
                        lin * 12.92
                    } else {
                        1.055 * lin.powf(1.0 / 2.4) - 0.055
                    };
                    let expected = f32_to_u32_clamped((enc * 255.0).round());
                    let actual = (got >> shift) & 255;
                    // near black one coverage step is several stored levels, so also allow a
                    // small step in linear light
                    let a = actual as f32 / 255.0;
                    let got_lin = if a <= 0.04045 {
                        a / 12.92
                    } else {
                        ((a + 0.055) / 1.055).powf(2.4)
                    };
                    assert!(
                        actual.abs_diff(expected) <= 2 || (got_lin - lin).abs() <= 0.004,
                        "kind {kind}, pixel {i}, channel {shift}: {actual} != {expected}"
                    );
                    lit += usize::from(actual != 0);
                }
            }
            assert!(lit > 30, "kind {kind} produced no clipped content");
        }
    }
}
