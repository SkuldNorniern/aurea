//! The GPU renderer shared by every backend. Frames go through the [`Renderer`](crate::Renderer)
//! trait.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_math::{ceil, floor};
use core::iter::repeat_n;
use core::time::Duration;
use log::{Level, log_enabled, trace};

use aurea_foundation::{AureaError, AureaResult};

use crate::capabilities::{Fallback, GpuFeatures};
use crate::clock::Instant;
use crate::cpu::CpuRasterizer;
use crate::cpu::damage::{changed_rects, merge_rects, union_rect};
use crate::frame::FrameOutput;
use crate::gpu::batch::RenderBatches;
use crate::memory::smaller_buffer;
use crate::recording::{RecordingContext, release_baked};
use crate::renderer::{DrawingContext, FrameOutcome, FrameWaker, Renderer};
use crate::scene::command::DrawCommand;
use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem, DisplayList};
use crate::surface::{Surface, SurfaceInfo, pixel_size};
use crate::types::{Image, PresentMode, Sampling};
use aurea_raster::geometry::rect::Rect;
use aurea_raster::numeric::f32_to_u32_clamped;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::color::Color;
use aurea_raster::raster::blend::BlendSpace;

use super::atlas::MaskAtlas;
use super::backend::{Gpu2dBackend, PixelFormat};
use super::frame_plan::FramePlan;
use super::resolve::{ResolveTimes, resolve_frame};
use super::texture_cache::TextureCache;
use super::{GpuCacheLimits, GpuCacheStats};

/// Host wall time of each renderer stage in the last `end_frame`. A stage that did not run is zero.
///
/// These are host clock times, not GPU timestamps. Recording and batch lowering are not in them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuFrameTimings {
    /// CPU fallback rasterization and layer composition.
    pub cpu: Duration,
    /// Image and glyph resolution, uploads and frame-plan construction.
    pub resolve: Duration,
    /// Of `resolve`: gradients and images, with their uploads.
    pub images: Duration,
    /// Of `resolve`: text masks, with their atlas uploads. A frame at a new zoom or font size
    /// shows its first glyphs here.
    pub glyphs: Duration,
    /// Backend presentation, including its uploads, conversion and host waits.
    pub present: Duration,
}

/// Draws frames on a [`Gpu2dBackend`]. Use it through the [`Renderer`](crate::Renderer) trait:
/// each frame is recorded, lowered, resolved and presented. For a window, build a `WgpuRenderer`
/// (feature `wgpu`) or a `ZenGpuRenderer` (feature `zengpu`) instead.
///
/// ```no_run
/// use aurea_render::{Fallback, Gpu2dBackend, Gpu2dRenderer, GpuCacheLimits};
///
/// // Leave out what the backend lacks instead of drawing the frame on the CPU, and keep
/// // fewer textures cached.
/// fn tune<B: Gpu2dBackend>(renderer: &mut Gpu2dRenderer<B>) {
///     renderer.set_fallback(Fallback::Partial);
///     renderer.set_gpu_cache_limits(GpuCacheLimits {
///         max_textures: 32,
///         max_bytes: 64 << 20,
///     });
/// }
/// ```
pub struct Gpu2dRenderer<B: Gpu2dBackend> {
    backend: B,
    display_list: DisplayList,
    batches: RenderBatches,
    texture_cache: TextureCache,
    atlas: MaskAtlas,
    frame_plan: FramePlan,
    frame_counter: u64,
    logical_width: u32,
    logical_height: u32,
    scale_factor: f32,
    pixels: Option<(u32, u32)>,
    configured: (u32, u32),
    fallback: Fallback,
    cpu: Option<CpuRasterizer>,
    cpu_rgba: Vec<u8>,
    last_on_cpu: bool,
    /// The space the CPU frames and layers mix colours in.
    blend_space: BlendSpace,
    warned_about_dropped: bool,
    layers: CpuLayers,
    presented: PresentedFrame,
    timer: FrameTimer,
    /// Damage the platform asked for, in physical pixels, joined to the next frame's.
    pending_damage: Option<Rect>,
    /// The regions the frame being presented redraws, or none for all of it.
    region: Vec<Rect>,
    /// The share of the target the grown damage may cover for a partial redraw.
    damage_share: f32,
    /// Frames left that keep their target for partial redraws; refilled by each frame with
    /// little damage, so a run of whole redraws (a scroll) lets the kept frame go.
    keep_for: u32,
}

/// Separate regions a partial frame redraws at most.
const DAMAGE_RECTS: usize = 4;

/// Share of the target the damage may cover by default for a partial redraw.
const DAMAGE_SHARE: f32 = 0.25;

/// Frames a target is kept after the last one with little damage.
const KEEP_FRAMES: u32 = 120;

/// The frame's CPU runs, one per level that holds CPU items, and each run's pixels.
#[derive(Default)]
struct CpuLayers {
    rasterizers: Vec<CpuRasterizer>,
    /// Items of each run, in frame order.
    lists: Vec<DisplayList>,
    /// Each item's level: CPU items sit on even levels, textures on odd ones.
    levels: Vec<usize>,
    /// The bounds of everything on each level so far.
    reach: Vec<Option<Rect>>,
    /// The run drawing each even level, or `usize::MAX`.
    run_of: Vec<usize>,
    /// The frame's textures by level, in frame order within one.
    order: Vec<usize>,
    /// The run's pixels and where they go; `None` when the run draws nothing.
    images: Vec<Option<(Image, Rect)>>,
    /// What is shown from the runs and textures, in order.
    composite: DisplayList,
}

impl CpuLayers {
    fn release(&mut self) {
        self.rasterizers.clear();
        self.images.clear();
        self.lists.clear();
        self.levels.clear();
        self.reach.clear();
        self.run_of.clear();
        self.order.clear();
        self.composite.clear();
    }

    /// Gives each item a level above every earlier item it may overlap, CPU items on even levels
    /// and textures on odd ones. A level draws together, so the frame costs a run per level, not
    /// one per texture. Returns the top level.
    fn assign_levels(&mut self, items: &[DisplayItem]) -> usize {
        self.levels.clear();
        self.reach.clear();
        self.order.clear();
        for (at, item) in items.iter().enumerate() {
            let texture = is_texture(&item.command);
            let bounds = finite_or_everywhere(item.bounds);
            let mut level = usize::from(texture);
            for (below, reach) in self.reach.iter().enumerate() {
                if reach.is_some_and(|r| !clear_of(bounds, &[r])) {
                    let same_kind = below % 2 == usize::from(texture);
                    level = level.max(if same_kind { below } else { below + 1 });
                }
            }
            if self.reach.len() <= level {
                self.reach.resize(level + 1, None);
            }
            let reach = &mut self.reach[level];
            *reach = Some(reach.map_or(bounds, |r| union_rects(r, bounds)));
            self.levels.push(level);
            if texture {
                self.order.push(at);
            }
        }
        let levels = &self.levels;
        self.order.sort_by_key(|&at| levels[at]);
        self.reach.len().saturating_sub(1)
    }

    /// Fills one list per level up to `top` that holds CPU items.
    fn fill_runs(&mut self, items: &[DisplayItem], top: usize) {
        self.run_of.clear();
        self.run_of.resize(top + 1, usize::MAX);
        for (item, &level) in items.iter().zip(&self.levels) {
            if !is_texture(&item.command) {
                self.run_of[level] = 0;
            }
        }
        let mut runs = 0;
        for run in &mut self.run_of {
            if *run == 0 {
                *run = runs;
                runs += 1;
            }
        }
        for k in 0..runs {
            self.open_run(k);
        }
        for (at, (item, &level)) in items.iter().zip(&self.levels).enumerate() {
            if is_texture(&item.command) {
                continue;
            }
            let k = self.run_of[level];
            // A first run that textures precede starts transparent, or its default clear would
            // cover them.
            if k == 0 && at > 0 && self.lists[0].is_empty() {
                self.lists[0].push(plain_item(transparent_clear()));
            }
            self.lists[k].push(item.clone());
        }
        self.lists.truncate(runs);
    }

    /// Opens run `index` as an empty list. Runs after the first start transparent so textures
    /// before them stay visible.
    fn open_run(&mut self, index: usize) {
        if self.lists.len() <= index {
            self.lists.push(DisplayList::new());
        }
        let list = &mut self.lists[index];
        list.clear();
        if index > 0 {
            list.push(plain_item(transparent_clear()));
        }
    }
}

/// What the last presented frame showed, so an identical frame is not presented again.
#[derive(Default)]
struct PresentedFrame {
    target: Option<PresentedTarget>,
    items: Vec<(CacheKey, Rect)>,
}

impl PresentedFrame {
    fn matches(&self, target: PresentedTarget, items: &[DisplayItem]) -> bool {
        self.target == Some(target)
            && items.len() == self.items.len()
            && items
                .iter()
                .zip(&self.items)
                .all(|(item, &(key, bounds))| item.cache_key == key && item.bounds == bounds)
    }

    fn remember(&mut self, target: PresentedTarget, items: &[DisplayItem]) {
        self.target = Some(target);
        self.items.clear();
        self.items
            .extend(items.iter().map(|item| (item.cache_key, item.bounds)));
    }
}

/// Host stage timers, off unless enabled. The sample covers the last `end_frame`.
#[derive(Default)]
struct FrameTimer {
    enabled: bool,
    sample: Option<GpuFrameTimings>,
}

/// The stage a timed span belongs to.
#[derive(Clone, Copy)]
enum Stage {
    Cpu,
    Resolve,
    Present,
}

impl FrameTimer {
    fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.sample = None;
        }
        self.enabled = enabled;
    }

    fn begin_frame(&mut self) {
        self.sample = self.enabled.then(GpuFrameTimings::default);
    }

    fn start(&self) -> Option<Instant> {
        (self.enabled || log_enabled!(Level::Trace)).then(Instant::now)
    }

    fn split_resolve(&mut self, times: &ResolveTimes) {
        trace!(
            "gpu frame resolve: images {:?}, glyphs {:?}",
            times.images, times.glyphs
        );
        if let Some(sample) = self.sample.as_mut() {
            sample.images = times.images;
            sample.glyphs = times.glyphs;
        }
    }

    fn stop(&mut self, started: Option<Instant>, stage: Stage) {
        let Some(started) = started else {
            return;
        };
        let elapsed = started.elapsed();
        let name = match stage {
            Stage::Cpu => "cpu",
            Stage::Resolve => "resolve",
            Stage::Present => "present",
        };
        trace!("gpu frame {name}: {elapsed:?}");
        let Some(sample) = self.sample.as_mut() else {
            return;
        };
        match stage {
            Stage::Cpu => sample.cpu = elapsed,
            Stage::Resolve => sample.resolve = elapsed,
            Stage::Present => sample.present = elapsed,
        }
    }
}

/// The target a presented frame was drawn to. A change to it means presenting again.
#[derive(Clone, Copy, PartialEq)]
struct PresentedTarget {
    logical: (u32, u32),
    scale: f32,
    pixels: Option<(u32, u32)>,
    physical: (u32, u32),
}

impl<B: Gpu2dBackend> Gpu2dRenderer<B> {
    /// Wraps `backend` in a renderer for a `width` by `height` area of logical pixels at
    /// `scale_factor`. A scale below 1.0 counts as 1.0.
    pub fn from_backend(backend: B, width: u32, height: u32, scale_factor: f32) -> Self {
        Self {
            backend,
            display_list: DisplayList::new(),
            batches: RenderBatches::default(),
            texture_cache: TextureCache::new(),
            atlas: MaskAtlas::default(),
            frame_plan: FramePlan::new(),
            frame_counter: 0,
            warned_about_dropped: false,
            fallback: Fallback::default(),
            cpu: None,
            cpu_rgba: Vec::new(),
            last_on_cpu: false,
            blend_space: BlendSpace::default(),
            layers: CpuLayers::default(),
            presented: PresentedFrame::default(),
            timer: FrameTimer::default(),
            pending_damage: None,
            region: Vec::new(),
            damage_share: DAMAGE_SHARE,
            keep_for: 0,
            logical_width: width,
            logical_height: height,
            scale_factor: scale_factor.max(1.0),
            pixels: None,
            configured: pixel_size(width, height, scale_factor, None),
        }
    }

    fn suspended(&self) -> bool {
        self.logical_width == 0 || self.logical_height == 0
    }

    fn target_now(&self) -> PresentedTarget {
        PresentedTarget {
            logical: (self.logical_width, self.logical_height),
            scale: self.scale_factor,
            pixels: self.pixels,
            physical: self.physical_size(),
        }
    }

    /// Whether the display list draws exactly what the target already shows.
    fn matches_presented(&self) -> bool {
        let items = self.display_list.items();
        // An app texture can change in place under the same handle, so a frame drawing one is
        // always presented.
        if items.iter().any(|item| is_texture(&item.command)) {
            return false;
        }
        self.presented.matches(self.target_now(), items)
    }

    /// Sets what happens to a frame the backend cannot draw all of. `Fallback::CpuFrame`, the
    /// default, draws the whole frame on the CPU and shows it through the backend.
    /// `Fallback::Partial` draws what the backend can and leaves the rest out.
    pub fn set_fallback(&mut self, fallback: Fallback) {
        self.fallback = fallback;
    }

    /// Sets the image cache limits, and drops unpinned textures until they fit. Textures the last
    /// frame drew stay even above the limits.
    pub fn set_gpu_cache_limits(&mut self, limits: GpuCacheLimits) {
        self.texture_cache
            .set_limits(limits, &mut self.backend, self.frame_counter);
    }

    /// The image cache's texture count and bytes now, and the limits in force.
    pub fn gpu_cache_stats(&self) -> GpuCacheStats {
        self.texture_cache.stats()
    }

    /// Turns host stage timers on or off. Off by default, so frames make no clock reads. Call
    /// between frames. The next `end_frame` makes a new sample.
    pub fn set_gpu_timing_enabled(&mut self, enabled: bool) {
        self.timer.set_enabled(enabled);
    }

    /// Stage times of the last `end_frame`, or `None` while timing is off.
    pub fn gpu_frame_timings(&self) -> Option<GpuFrameTimings> {
        self.timer.sample
    }

    /// Sets the share of the target, 0.0 to 1.0, the damage may cover for a partial redraw; more
    /// goes whole. 0.25 by default; 0.0 always redraws whole. Meant for measuring.
    pub fn set_damage_share_limit(&mut self, share: f32) {
        self.damage_share = if share.is_nan() {
            DAMAGE_SHARE
        } else {
            share.clamp(0.0, 1.0)
        };
    }

    /// The regions the last frame redrew, in physical pixels after merging. Empty when it redrew
    /// all of the target, or presented nothing.
    pub fn last_redraw(&self) -> &[Rect] {
        &self.region
    }

    /// The kinds of drawing the last frame used that the backend lacks. Empty when the backend has
    /// every kind the frame used.
    pub fn last_frame_missing(&self) -> GpuFeatures {
        self.backend.features().missing(self.batches.needs)
    }

    fn has_textures_since_clear(&self) -> bool {
        self.display_list
            .items_since_clear()
            .iter()
            .any(|item| is_texture(&item.command))
    }

    fn present_on_cpu(&mut self) -> AureaResult<FrameOutcome> {
        if self.has_textures_since_clear() && self.backend.features().textures {
            return self.present_layered();
        }
        self.layers.release();
        let started = self.timer.start();
        let info = self.surface_info();
        let space = self.blend_space;
        let cpu = self.cpu.get_or_insert_with(|| {
            let mut cpu = CpuRasterizer::new(info.width, info.height);
            cpu.set_blend_space(space);
            cpu
        });
        configure_layer(cpu, &info)?;
        let outcome = cpu.render_recorded(&mut self.display_list)?;
        self.timer.stop(started, Stage::Cpu);
        if outcome == FrameOutcome::Unchanged && self.last_on_cpu {
            return Ok(FrameOutcome::Unchanged);
        }
        let Some(frame) = cpu.frame_output() else {
            return Ok(FrameOutcome::Retry);
        };
        let (width, height) = (frame.width, frame.height);
        let bgra = frame.bytes();
        let started = self.timer.start();
        let presented = if self.backend.accepts_pixel_format(PixelFormat::Bgra8) {
            self.backend
                .present_pixels(bgra, PixelFormat::Bgra8, width, height)
        } else {
            if outcome != FrameOutcome::Unchanged || self.cpu_rgba.len() != bgra.len() {
                swizzle_into(&mut self.cpu_rgba, bgra);
            }
            self.backend
                .present_pixels(&self.cpu_rgba, PixelFormat::Rgba8, width, height)
        };
        self.last_on_cpu = presented.as_ref().is_ok_and(|o| !o.needs_redraw());
        self.timer.stop(started, Stage::Present);
        presented
    }

    fn present_layered(&mut self) -> AureaResult<FrameOutcome> {
        let started = self.timer.start();
        let top = self.split_into_levels();
        let info = self.surface_info();
        let runs = self.layers.lists.len();
        self.layers.rasterizers.truncate(runs);
        self.layers.images.truncate(runs);
        while self.layers.rasterizers.len() < runs {
            let mut layer = CpuRasterizer::new(info.width, info.height);
            layer.set_blend_space(self.blend_space);
            self.layers.rasterizers.push(layer);
            self.layers.images.push(None);
        }
        self.layers.composite.clear();
        let items = self.display_list.items_since_clear();
        let mut textures = self.layers.order.iter().peekable();
        for level in 0..=top {
            if level % 2 == 1 {
                while let Some(&at) = textures.next_if(|&&at| self.layers.levels[at] == level) {
                    self.layers.composite.push(items[at].clone());
                }
                continue;
            }
            let k = self.layers.run_of[level];
            if k == usize::MAX {
                continue;
            }
            let list = &mut self.layers.lists[k];
            let rasterizer = &mut self.layers.rasterizers[k];
            let kept = &mut self.layers.images[k];
            configure_layer(rasterizer, &info)?;
            if rasterizer.render_recorded(list)? != FrameOutcome::Unchanged || kept.is_none() {
                *kept = layer_image(rasterizer, list);
            }
            if let Some((image, at)) = kept.clone() {
                self.layers
                    .composite
                    .push(plain_item(DrawCommand::DrawImageRect(
                        image,
                        at,
                        Sampling::Nearest,
                    )));
            }
        }
        self.timer.stop(started, Stage::Cpu);
        self.last_on_cpu = false;
        self.batches.lower_into(&self.layers.composite);
        self.present_batches()
    }

    /// Splits the frame's items by level, one list per used CPU level. Returns the top level.
    fn split_into_levels(&mut self) -> usize {
        let items = self.display_list.items_since_clear();
        let top = self.layers.assign_levels(items);
        self.layers.fill_runs(items, top);
        top
    }

    /// The regions of the last frame this one changes, when the backend kept that frame and the
    /// rest can stay: little damage, an opaque clear, nothing read back from the frame. Empty
    /// redraws all of it.
    fn redraw_region(&mut self) -> Vec<Rect> {
        let target = self.target_now();
        let items = self.display_list.items();
        let pending = self.pending_damage.take();
        let changed = (self.presented.target == Some(target))
            .then(|| changed_rects(items, &self.presented.items, DAMAGE_RECTS))
            .flatten()
            .map(|mut rects| {
                rects.extend(pending);
                merge_rects(&mut rects, DAMAGE_RECTS);
                rects
            })
            .filter(|rects| !rects.is_empty());
        let (w, h) = target.physical;
        let (wf, hf) = (w as f32, h as f32);
        let share = self.damage_share;
        // a pixel more around, for antialiased edges, out to whole pixels
        let grow = |r: Rect| {
            let (x0, y0) = (floor(r.x - 1.0).max(0.0), floor(r.y - 1.0).max(0.0));
            let (x1, y1) = (
                ceil(r.x + r.width + 1.0).min(wf),
                ceil(r.y + r.height + 1.0).min(hf),
            );
            Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
        };
        // a share at most: past it, a scissored pass per rect costs more than one whole redraw
        // (`cargo bench --bench gpu --features zengpu`)
        let small = changed
            .map(|rects| rects.into_iter().map(grow).collect::<Vec<_>>())
            .filter(|rects| {
                share > 0.0
                    && rects.iter().map(|r| r.width * r.height).sum::<f32>() <= wf * hf * share
            });
        self.keep_for = match small {
            Some(_) => KEEP_FRAMES,
            None => self.keep_for.saturating_sub(1),
        };
        let opaque_clear = self
            .display_list
            .items_since_clear()
            .first()
            .is_some_and(|item| matches!(item.command, DrawCommand::Clear(c) if c.a == 255));
        let reads_frame = items.iter().any(|item| {
            is_texture(&item.command)
                || matches!(item.command, DrawCommand::Backdrop(..))
                || item.blend_mode != BlendMode::Normal
        });
        small
            .filter(|_| opaque_clear && !reads_frame && self.backend.kept_frame(w, h))
            .unwrap_or_default()
    }

    fn present_batches(&mut self) -> AureaResult<FrameOutcome> {
        let (pw, ph) = self.physical_size();
        self.frame_plan.viewport_width = pw;
        self.frame_plan.viewport_height = ph;
        let fc = self.frame_counter;
        let started = self.timer.start();
        let resolved = resolve_frame(
            &self.batches,
            &mut self.texture_cache,
            &mut self.atlas,
            &mut self.backend,
            fc,
            &mut self.frame_plan,
            started.is_some(),
        );
        self.frame_plan.damage.clone_from(&self.region);
        self.frame_plan.keep = self.keep_for > 0;
        self.timer.stop(started, Stage::Resolve);
        if let Ok(times) = &resolved {
            self.timer.split_resolve(times);
        }
        let resolved = resolved.map(|_| ());
        let presented = match resolved {
            Ok(()) => self.present_resolved(),
            Err(e) => Err(e),
        };
        recover(presented)
    }

    fn present_resolved(&mut self) -> AureaResult<FrameOutcome> {
        let started = self.timer.start();
        let result =
            self.backend
                .present_frame(&self.frame_plan, &self.batches.rects, &self.batches.shapes);
        self.timer.stop(started, Stage::Present);
        result
    }

    /// The device backend, for calls the renderer does not make.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// The device backend, mutably.
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Frees what memory pressure can take back, between frames: the textures the last presented
    /// frame did not draw, the batch caches, and the CPU fallback's scratch. The next frame
        release_baked();
    /// uploads and rebuilds what it draws.
    pub fn trim_memory(&mut self) {
        self.display_list.trim_memory();
        self.layers.release();
        self.cpu_rgba = Vec::new();
        self.frame_plan = FramePlan::new();
        self.batches.trim_memory();
        self.texture_cache.prune_dropped(&mut self.backend);
        self.texture_cache
            .trim_unpinned(&mut self.backend, self.frame_counter);
        self.atlas.release(&mut self.backend, self.frame_counter);
        if !self.last_on_cpu {
            self.cpu = None;
        } else if let Some(cpu) = self.cpu.as_mut() {
            cpu.trim_memory();
        }
        self.backend.trim_memory();
    }

    fn physical_size(&self) -> (u32, u32) {
        self.surface_info().pixel_size()
    }

    fn surface_info(&self) -> SurfaceInfo {
        SurfaceInfo {
            width: self.logical_width,
            height: self.logical_height,
            scale_factor: self.scale_factor,
            pixels: self.pixels,
        }
    }

    fn report_dropped(&mut self) {
        if self.batches.dropped == 0 || self.warned_about_dropped {
            return;
        }
        self.warned_about_dropped = true;
        log::warn!(
            "GPU backend has no form for {} draw(s) in this frame; they are missing from it. Paths, non-normal blend modes and the legacy text commands are not implemented here yet. A canvas needing them wants the CPU renderer.",
            self.batches.dropped,
        );
    }
}

impl<B: Gpu2dBackend> Renderer for Gpu2dRenderer<B> {
    fn init(&mut self, _surface: Surface, info: SurfaceInfo) -> AureaResult<()> {
        self.configure(info)
    }

    fn resize(&mut self, width: u32, height: u32) -> AureaResult<()> {
        self.configure(SurfaceInfo::new(width, height, self.scale_factor))
    }

    fn configure(&mut self, info: SurfaceInfo) -> AureaResult<()> {
        self.logical_width = info.width;
        self.logical_height = info.height;
        self.scale_factor = info.scale_factor.max(1.0);
        self.pixels = info.pixels;
        self.display_list.clear();
        if self.suspended() {
            return Ok(());
        }
        let size = self.physical_size();
        if size != self.configured {
            self.backend.resize(size.0, size.1)?;
            self.configured = size;
        }
        Ok(())
    }

    fn begin_frame(&mut self) -> AureaResult<Box<dyn DrawingContext + '_>> {
        self.backend.begin_frame()?;
        if self.backend.take_landed() {
            // the same list now draws other pixels
            self.presented.target = None;
        }
        self.texture_cache.prune_dropped(&mut self.backend);
        self.display_list.clear();
        let mut ctx = RecordingContext::new(
            &mut self.display_list,
            self.logical_width,
            self.logical_height,
        );
        ctx.set_scale_factor(self.scale_factor);
        // Keep path clips as clips. A backend without them gets the fallback in end_frame.
        ctx.set_path_clips(true);
        Ok(Box::new(ctx))
    }

    fn end_frame(&mut self) -> AureaResult<FrameOutcome> {
        self.timer.begin_frame();
        if self.suspended() {
            self.presented.target = None;
            self.region.clear();
            return Ok(FrameOutcome::Suspended);
        }
        if self.matches_presented() {
            self.region.clear();
            return Ok(FrameOutcome::Unchanged);
        }
        self.frame_counter += 1;
        self.region = self.redraw_region();
        self.batches.blend_modes = self.backend.features().blend_modes;
        self.batches.lower_region(&self.display_list, &self.region);
        let missing = self.backend.features().missing(self.batches.needs);
        let presented = if !missing.is_empty() && self.fallback == Fallback::CpuFrame {
            self.present_on_cpu()
        } else {
            self.layers.release();
            self.last_on_cpu = false;
            self.report_dropped();
            self.present_batches()
        };
        let presented = recover(presented);
        if presented.is_ok() {
            self.texture_cache.prune_dropped(&mut self.backend);
            self.texture_cache
                .finish_frame(&mut self.backend, self.frame_counter);
        }
        match &presented {
            Ok(FrameOutcome::Presented) => {
                let target = self.target_now();
                self.presented.remember(target, self.display_list.items());
            }
            Ok(FrameOutcome::Unchanged) => self.region.clear(),
            _ => self.presented.target = None,
        }
        presented
    }

    fn cleanup(&mut self) {
        self.display_list.clear();
    }

    fn set_damage(&mut self, damage: Option<Rect>) {
        let s = self.scale_factor;
        self.pending_damage = damage
            .map(|r| Rect::new(r.x * s, r.y * s, r.width * s, r.height * s))
            .map(|r| self.pending_damage.map_or(r, |p| union_rect(p, r)));
    }

    fn display_list(&self) -> Option<&DisplayList> {
        Some(&self.display_list)
    }

    fn retain_items(&mut self, keep: &mut dyn FnMut(&DisplayItem) -> bool) {
        self.display_list.retain(keep);
    }

    fn features(&self) -> GpuFeatures {
        self.backend.features()
    }

    fn trim_memory(&mut self) {
        Self::trim_memory(self);
    }

    fn set_gpu_cache_limits(&mut self, limits: GpuCacheLimits) {
        Self::set_gpu_cache_limits(self, limits);
    }

    fn gpu_cache_stats(&self) -> Option<GpuCacheStats> {
        Some(Self::gpu_cache_stats(self))
    }

    fn set_gpu_timing_enabled(&mut self, enabled: bool) {
        Self::set_gpu_timing_enabled(self, enabled);
    }

    fn set_present_mode(&mut self, mode: PresentMode) -> AureaResult<()> {
        self.backend.set_present_mode(mode)
    }

    fn wants_frame(&self) -> bool {
        self.backend.wants_frame()
    }

    fn set_waker(&mut self, waker: FrameWaker) {
        self.backend.set_waker(waker);
    }

    fn set_blend_space(&mut self, space: BlendSpace) {
        if space != self.blend_space {
            // the CPU frames start over in the new space
            self.blend_space = space;
            self.cpu = None;
            self.layers.release();
            self.presented.target = None;
            self.last_on_cpu = false;
        }
        match self.backend.set_blend_space(space) {
            // the target was remade, so the next frame draws in full
            Ok(true) => {
                self.presented.target = None;
                self.last_on_cpu = false;
            }
            Ok(false) => {}
            Err(e) => log::error!("[gpu] blend space {space:?}: {e:?}"),
        }
    }

    fn gpu_frame_timings(&self) -> Option<GpuFrameTimings> {
        Self::gpu_frame_timings(self)
    }

    fn frame_output(&self) -> Option<FrameOutput<'_>> {
        let (words, width, height) = self.backend.frame_pixels()?;
        FrameOutput::new(words, width, height)
    }
}

fn plain_item(command: DrawCommand) -> DisplayItem {
    DisplayItem::new(
        DisplayIndex(0),
        CacheKey::from_hash(0),
        Rect::new(0.0, 0.0, 0.0, 0.0),
        false,
        BlendMode::Normal,
        command,
    )
}

fn transparent_clear() -> DrawCommand {
    DrawCommand::Clear(Color::rgba(0, 0, 0, 0))
}

fn is_texture(command: &DrawCommand) -> bool {
    matches!(
        command,
        DrawCommand::DrawTexture(..) | DrawCommand::DrawTextureQuad(..)
    )
}

/// Brings a layer's surface in line with `info`, configuring it only when it changed.
fn configure_layer(rasterizer: &mut CpuRasterizer, info: &SurfaceInfo) -> AureaResult<()> {
    let same = rasterizer.logical_size() == (info.width, info.height)
        && rasterizer.scale_factor() == info.scale_factor
        && rasterizer.pixel_size() == info.pixel_size();
    if same {
        return Ok(());
    }
    rasterizer.configure(info.clone())
}

/// Converts the CPU frame's BGRA into `dst` as RGBA, reusing `dst`'s storage.
fn swizzle_into(dst: &mut Vec<u8>, bgra: &[u8]) {
    if let Some(compact) = smaller_buffer(dst.capacity(), bgra.len()) {
        *dst = compact;
    }
    dst.clear();
    dst.reserve(bgra.len());
    let (pixels, _) = bgra.as_chunks::<4>();
    for &[b, g, r, a] in pixels {
        dst.extend_from_slice(&[r, g, b, a]);
    }
}

/// Same pad as the rasterizer's item clip.
const LAYER_PAD: f32 = 3.0;

/// The area `list` draws in, as `x, y, width, height`. `None` for an opaque clear or an item
/// with no area.
fn layer_extent(list: &DisplayList, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let mut drawn: Option<Rect> = None;
    for item in list.items() {
        if let DrawCommand::Clear(color) = item.command {
            if color.a == 0 {
                continue;
            }
            return None;
        }
        let b = item.bounds;
        if !(b.width > 0.0 && b.height > 0.0) {
            return None;
        }
        drawn = Some(drawn.map_or(b, |all| all.union(b)));
    }
    let drawn = drawn?.inset(-LAYER_PAD);
    let x = f32_to_u32_clamped(floor(drawn.x)).min(width);
    let y = f32_to_u32_clamped(floor(drawn.y)).min(height);
    let right = f32_to_u32_clamped(ceil(drawn.right())).min(width);
    let bottom = f32_to_u32_clamped(ceil(drawn.bottom())).min(height);
    Some((x, y, right.saturating_sub(x), bottom.saturating_sub(y)))
}

/// Whether `bounds`, with room for its antialiasing, touches none of `rects`.
/// `bounds`, or a rect covering everything when it has no finite extent.
fn finite_or_everywhere(bounds: Rect) -> Rect {
    if [bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
    {
        bounds
    } else {
        Rect::new(-1e9, -1e9, 2e9, 2e9)
    }
}

fn union_rects(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (x1, y1) = (
        (a.x + a.width).max(b.x + b.width),
        (a.y + a.height).max(b.y + b.height),
    );
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

fn clear_of(bounds: Rect, rects: &[Rect]) -> bool {
    const REACH: f32 = 3.0;
    if !bounds.width.is_finite() || !bounds.height.is_finite() {
        return false;
    }
    rects.iter().all(|r| {
        bounds.x + bounds.width + REACH <= r.x
            || r.x + r.width + REACH <= bounds.x
            || bounds.y + bounds.height + REACH <= r.y
            || r.y + r.height + REACH <= bounds.y
    })
}

/// Cropped RGBA of `layer` as drawn by `list`, and where it goes.
fn layer_image(layer: &CpuRasterizer, list: &DisplayList) -> Option<(Image, Rect)> {
    let frame = layer.frame_output()?;
    let (x, y, width, height) =
        layer_extent(list, frame.width, frame.height).unwrap_or((0, 0, frame.width, frame.height));
    if width == 0 || height == 0 {
        return None;
    }
    let bgra = frame.bytes();
    let (stride, row) = (frame.width as usize * 4, width as usize * 4);
    // Exact length, so the Arc is built in one allocation.
    let mut rgba: Arc<[u8]> = repeat_n(0, row * height as usize).collect();
    let out = Arc::get_mut(&mut rgba)?;
    let from = y as usize * stride + x as usize * 4;
    for (out, line) in out.chunks_exact_mut(row).zip(bgra[from..].chunks(stride)) {
        for (out, &[b, g, r, a]) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(line.as_chunks::<4>().0)
        {
            *out = [r, g, b, a];
        }
    }
    let at = Rect::new(x as f32, y as f32, width as f32, height as f32);
    Some((Image::from_shared(width, height, rgba), at))
}

fn recover(outcome: AureaResult<FrameOutcome>) -> AureaResult<FrameOutcome> {
    match outcome {
        Err(AureaError::DeviceLost) => Ok(FrameOutcome::Recreate),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::batch::{DrawRef, RectInstance, ShapeInstance};
    use crate::types::GpuTexture;
    use alloc::sync::Arc;
    use aurea_raster::geometry::point::Point;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::color::Color;
    #[cfg(feature = "zengpu")]
    use zengpu::TextureHandle;

    struct Probe {
        resized: Vec<(u32, u32)>,
        outcome: FrameOutcome,
        features: GpuFeatures,
        drawn: usize,
        pixels: Vec<(u32, u32, PixelFormat, [u8; 4])>,
        last: Vec<u8>,
        accepts_bgra: bool,
        orders: Vec<Vec<DrawRef>>,
        uploads: usize,
        batches: usize,
        evicted: usize,
        bound: usize,
        pixels_device_lost: bool,
        keeps_frame: bool,
        remakes_target: bool,
    }

    impl Gpu2dBackend for Probe {
        fn kept_frame(&self, _: u32, _: u32) -> bool {
            self.keeps_frame
        }

        fn set_blend_space(&mut self, _: BlendSpace) -> AureaResult<bool> {
            Ok(self.remakes_target)
        }

        fn resize(&mut self, w: u32, h: u32) -> AureaResult<()> {
            self.resized.push((w, h));
            Ok(())
        }

        fn upload_image(&mut self, _: u32, _: u32, _: &[u8]) -> AureaResult<u32> {
            self.uploads += 1;
            Ok(0)
        }

        fn upload_images(&mut self, images: &[(u32, u32, &[u8])]) -> AureaResult<Vec<u32>> {
            self.batches += 1;
            images
                .iter()
                .map(|&(w, h, rgba)| self.upload_image(w, h, rgba))
                .collect()
        }

        fn bind_texture(&mut self, texture: GpuTexture) -> AureaResult<u32> {
            self.bound += 1;
            Ok(texture.index)
        }

        fn features(&self) -> GpuFeatures {
            self.features
        }

        fn evict_image(&mut self, _: u32) {
            self.evicted += 1;
        }

        fn present_frame(
            &mut self,
            plan: &FramePlan,
            _: &[RectInstance],
            _: &[ShapeInstance],
        ) -> AureaResult<FrameOutcome> {
            self.drawn += 1;
            self.orders.push(plan.order.clone());
            Ok(self.outcome)
        }

        fn accepts_pixel_format(&self, format: PixelFormat) -> bool {
            format == PixelFormat::Rgba8 || (self.accepts_bgra && format == PixelFormat::Bgra8)
        }

        fn present_pixels(
            &mut self,
            pixels: &[u8],
            format: PixelFormat,
            w: u32,
            h: u32,
        ) -> AureaResult<FrameOutcome> {
            if self.pixels_device_lost {
                return Err(AureaError::DeviceLost);
            }
            let at = ((h / 2 * w + w / 2) * 4) as usize;
            let px = [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]];
            self.pixels.push((w, h, format, px));
            self.last = pixels.to_vec();
            Ok(self.outcome)
        }
    }

    fn renderer(outcome: FrameOutcome) -> Gpu2dRenderer<Probe> {
        with_features(outcome, GpuFeatures::ALL)
    }

    fn with_features(outcome: FrameOutcome, features: GpuFeatures) -> Gpu2dRenderer<Probe> {
        let probe = Probe {
            resized: Vec::new(),
            outcome,
            features,
            drawn: 0,
            pixels: Vec::new(),
            last: Vec::new(),
            accepts_bgra: false,
            orders: Vec::new(),
            uploads: 0,
            batches: 0,
            evicted: 0,
            bound: 0,
            pixels_device_lost: false,
            keeps_frame: false,
            remakes_target: false,
        };
        Gpu2dRenderer::from_backend(probe, 100, 50, 1.0)
    }

    #[test]
    fn new_plain_images_upload_in_one_batch() {
        let mut r = renderer(FrameOutcome::Presented);
        let images: Vec<_> = (0..3).map(|_| Image::new(1, 1, vec![255; 4])).collect();
        let smooth = Image::new(1, 1, vec![255; 4]);
        {
            let mut ctx = r.begin_frame().expect("begin");
            for image in images.iter().chain(&images[..1]) {
                ctx.draw_image(image, Point::new(0.0, 0.0)).expect("image");
            }
            ctx.set_sampling(Sampling::Smooth).expect("sampling");
            ctx.draw_image(&smooth, Point::new(0.0, 0.0))
                .expect("smooth");
        }
        r.end_frame().expect("frame");
        assert_eq!(
            (r.backend().batches, r.backend().uploads),
            (1, 4),
            "three plain images share one batch, a repeat uploads once, the smooth one has a batch of its own"
        );
        {
            let mut ctx = r.begin_frame().expect("begin");
            for image in &images {
                ctx.draw_image(image, Point::new(0.0, 0.0)).expect("image");
            }
        }
        r.end_frame().expect("frame");
        assert_eq!(
            (r.backend().batches, r.backend().uploads),
            (1, 4),
            "cached images do not upload again"
        );
    }

    #[test]
    fn new_tiles_do_not_evict_cached_tiles_used_later_in_the_same_frame() {
        for limits in [
            GpuCacheLimits {
                max_textures: 2,
                max_bytes: usize::MAX,
            },
            GpuCacheLimits {
                max_textures: usize::MAX,
                max_bytes: 8,
            },
        ] {
            let mut r = renderer(FrameOutcome::Presented);
            r.set_gpu_cache_limits(limits);
            let images: Vec<_> = (0..4).map(|_| Image::new(1, 1, vec![255; 4])).collect();
            for count in [3, 4, 4] {
                {
                    let mut ctx = r.begin_frame().expect("begin");
                    // A newly visible tile comes before the cached tiles when panning.
                    for image in images[..count].iter().rev() {
                        ctx.draw_image(image, Point::new(0.0, 0.0)).expect("image");
                    }
                }
                r.end_frame().expect("frame");
                assert_eq!(r.backend().uploads, count, "only new tiles upload");
                assert_eq!(
                    r.backend().evicted,
                    0,
                    "visible tiles stay cached above the soft limits"
                );
            }
        }
    }

    #[test]
    fn smaller_gpu_and_cpu_frames_trim_an_oversized_texture_cache() {
        for cpu_fallback in [false, true] {
            let mut r = with_features(
                FrameOutcome::Presented,
                GpuFeatures {
                    rounded_rects: false,
                    ..GpuFeatures::ALL
                },
            );
            r.texture_cache = TextureCache::with_capacity(2);
            let images = [
                Image::new(1, 1, vec![255; 4]),
                Image::new(1, 1, vec![255; 4]),
                Image::new(1, 1, vec![255; 4]),
            ];
            {
                let mut ctx = r.begin_frame().expect("begin");
                for image in &images {
                    ctx.draw_image(image, Point::new(0.0, 0.0)).expect("image");
                }
            }
            r.end_frame().expect("large frame");
            assert_eq!(r.backend().uploads, 3);
            assert_eq!(r.backend().evicted, 0);
            {
                let mut ctx = r.begin_frame().expect("begin");
                if cpu_fallback {
                    ctx.draw_round_rect(Rect::new(0.0, 0.0, 20.0, 20.0), 2.0, &Paint::new())
                        .expect("fallback");
                } else {
                    ctx.draw_image(&images[0], Point::new(0.0, 0.0))
                        .expect("cache hit");
                }
            }
            r.end_frame().expect("smaller frame");
            assert_eq!(r.backend().uploads, 3);
            assert_eq!(r.backend().evicted, 1);
        }
    }

    fn rounded_frame(r: &mut Gpu2dRenderer<Probe>) -> FrameOutcome {
        {
            let mut ctx = r.begin_frame().expect("begin");
            let paint = Paint::new().color(Color::rgb(220, 20, 60));
            ctx.draw_round_rect(Rect::new(0.0, 0.0, 100.0, 50.0), 8.0, &paint)
                .expect("draw");
        }
        r.end_frame().expect("end")
    }

    #[test]
    #[allow(clippy::cognitive_complexity)] // Verify each boundary of the same layered frame.
    fn consecutive_textures_only_allocate_cpu_layers_for_drawn_runs() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                textures: true,
                ..GpuFeatures::ALL
            },
        );
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        let draw = |r: &mut Gpu2dRenderer<Probe>, before: bool, after: bool| {
            let mut ctx = r.begin_frame().expect("begin");
            let paint = Paint::new().color(Color::rgb(220, 20, 60));
            if before {
                ctx.draw_round_rect(Rect::new(0.0, 0.0, 10.0, 10.0), 2.0, &paint)
                    .expect("before");
            }
            for _ in 0..150 {
                ctx.draw_texture(
                    texture,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                    Rect::new(0.0, 0.0, 4.0, 4.0),
                )
                .expect("tile");
            }
            if after {
                ctx.draw_round_rect(Rect::new(20.0, 20.0, 10.0, 10.0), 2.0, &paint)
                    .expect("after");
            }
            drop(ctx);
            assert_eq!(r.end_frame().expect("end"), FrameOutcome::Presented);
        };
        draw(&mut r, true, true);
        assert_eq!(
            r.layers.rasterizers.len(),
            1,
            "no full-frame surfaces between adjacent tiles, or over what is clear of them"
        );
        assert_eq!(r.backend().uploads, 1);
        assert_eq!(r.layers.composite.len(), 151);
        assert!(matches!(
            r.layers.composite.items()[0].command,
            DrawCommand::DrawImageRect(..)
        ));
        assert!(
            r.layers.composite.items()[1..151]
                .iter()
                .all(|i| matches!(i.command, DrawCommand::DrawTexture(..)))
        );
        draw(&mut r, false, true);
        assert_eq!(r.layers.rasterizers.len(), 1);
        assert!(matches!(
            r.layers.composite.items()[0].command,
            DrawCommand::DrawImageRect(..)
        ));
        let (image, _) = r.layers.images[0].as_ref().expect("overlay image");
        assert_eq!(
            &image.data[..4],
            &[0, 0, 0, 0],
            "overlay preserves preceding tiles"
        );
        draw(&mut r, true, false);
        assert_eq!(r.layers.rasterizers.len(), 1, "no empty trailing surface");
        assert!(matches!(
            r.layers.composite.items()[150].command,
            DrawCommand::DrawTexture(..)
        ));
    }

    #[test]
    fn labels_share_a_layer_whether_beside_tiles_or_over_them() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                textures: true,
                ..GpuFeatures::ALL
            },
        );
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        let paint = Paint::new().color(Color::rgb(220, 20, 60));
        let draw = |r: &mut Gpu2dRenderer<Probe>, label_y: f32| {
            let mut ctx = r.begin_frame().expect("begin");
            for i in 0..20 {
                let x = i as f32 * 30.0;
                ctx.draw_texture(
                    texture,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                    Rect::new(x, 0.0, 20.0, 20.0),
                )
                .expect("tile");
                ctx.draw_round_rect(Rect::new(x, label_y, 20.0, 10.0), 2.0, &paint)
                    .expect("label");
            }
            drop(ctx);
            assert_eq!(r.end_frame().expect("end"), FrameOutcome::Presented);
        };
        draw(&mut r, 40.0);
        assert_eq!(r.layers.rasterizers.len(), 1, "no label touches a tile");
        draw(&mut r, 5.0);
        assert_eq!(
            r.layers.rasterizers.len(),
            1,
            "every label over its tile shares the one layer above the tiles"
        );
        let order: Vec<bool> = r
            .layers
            .composite
            .items()
            .iter()
            .map(|i| matches!(i.command, DrawCommand::DrawTexture(..)))
            .collect();
        assert!(order[..20].iter().all(|t| *t) && !order[20]);
    }

    #[test]
    fn a_label_between_two_overlapping_tiles_stays_between_them() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                textures: true,
                ..GpuFeatures::ALL
            },
        );
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        let paint = Paint::new().color(Color::rgb(220, 20, 60));
        let mut ctx = r.begin_frame().expect("begin");
        let whole = Rect::new(0.0, 0.0, 1.0, 1.0);
        ctx.draw_texture(texture, whole, Rect::new(0.0, 0.0, 20.0, 20.0))
            .expect("under");
        ctx.draw_round_rect(Rect::new(5.0, 5.0, 10.0, 10.0), 2.0, &paint)
            .expect("label");
        ctx.draw_texture(texture, whole, Rect::new(10.0, 10.0, 20.0, 20.0))
            .expect("over");
        drop(ctx);
        r.end_frame().expect("end");
        let kinds: Vec<bool> = r
            .layers
            .composite
            .items()
            .iter()
            .map(|i| matches!(i.command, DrawCommand::DrawTexture(..)))
            .collect();
        assert_eq!(kinds, [true, false, true]);
    }

    #[test]
    fn a_cpu_frame_keeps_its_textures_in_order() {
        let features = GpuFeatures {
            rounded_rects: false,
            textures: true,
            ..GpuFeatures::ALL
        };
        let mut r = with_features(FrameOutcome::Presented, features);
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        let frame = |r: &mut Gpu2dRenderer<Probe>| {
            let mut ctx = r.begin_frame().expect("begin");
            let paint = Paint::new().color(Color::rgb(220, 20, 60));
            ctx.draw_rect(Rect::new(0.0, 0.0, 100.0, 50.0), &paint)
                .expect("rect");
            let all = Rect::new(0.0, 0.0, 1.0, 1.0);
            ctx.save().expect("save");
            ctx.rotate(0.2).expect("rotate imported texture");
            ctx.draw_texture(texture, all, Rect::new(10.0, 10.0, 20.0, 20.0))
                .expect("texture");
            ctx.restore().expect("restore");
            ctx.draw_round_rect(Rect::new(5.0, 5.0, 30.0, 30.0), 4.0, &paint)
                .expect("rounded");
            drop(ctx);
            r.end_frame().expect("end")
        };
        frame(&mut r);
        let probe = r.backend();
        assert!(probe.pixels.is_empty(), "not a flat CPU frame");
        assert_eq!(
            probe.orders[0],
            [DrawRef::Image(0), DrawRef::Image(1), DrawRef::Image(2)]
        );
        assert_eq!((probe.bound, probe.uploads), (1, 2));
        assert!(
            r.frame_plan.images[1].affine[0].abs() > 1.0,
            "rotated texture geometry survives layered resolve"
        );
        frame(&mut r);
        assert_eq!(
            r.backend().uploads,
            2,
            "unchanged layers are not uploaded again"
        );
        assert_eq!(r.layers.rasterizers.len(), 2);
        {
            r.begin_frame()
                .expect("begin")
                .draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &Paint::new())
                .expect("rect");
        }
        r.end_frame().expect("GPU frame");
        assert!(r.layers.rasterizers.is_empty() && r.layers.images.is_empty());
        assert!(r.layers.lists.is_empty() && r.layers.composite.items().is_empty());
    }

    #[test]
    fn returning_from_layers_presents_the_cached_cpu_frame() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                textures: true,
                ..GpuFeatures::ALL
            },
        );
        let cpu_frame = |r: &mut Gpu2dRenderer<Probe>| {
            {
                r.begin_frame()
                    .expect("begin")
                    .draw_round_rect(Rect::new(0.0, 0.0, 20.0, 20.0), 3.0, &Paint::new())
                    .expect("round rect");
            }
            r.end_frame().expect("CPU frame")
        };
        assert_eq!(cpu_frame(&mut r), FrameOutcome::Presented);
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        {
            let mut ctx = r.begin_frame().expect("begin");
            ctx.draw_round_rect(Rect::new(0.0, 0.0, 20.0, 20.0), 3.0, &Paint::new())
                .expect("round rect");
            ctx.draw_texture(
                texture,
                Rect::new(0.0, 0.0, 1.0, 1.0),
                Rect::new(2.0, 2.0, 4.0, 4.0),
            )
            .expect("texture");
        }
        r.end_frame().expect("layered frame");
        assert_eq!(r.layers.rasterizers.len(), 1);
        assert_eq!(
            cpu_frame(&mut r),
            FrameOutcome::Presented,
            "layered pixels must be replaced"
        );
        assert_eq!(r.backend().pixels.len(), 2);
        assert!(r.layers.rasterizers.is_empty() && r.layers.images.is_empty());
        assert_eq!(
            cpu_frame(&mut r),
            FrameOutcome::Unchanged,
            "standalone repeats still skip presentation"
        );
    }

    #[test]
    fn fewer_embedded_textures_release_unused_cpu_layers_and_their_images() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                textures: true,
                ..GpuFeatures::ALL
            },
        );
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        let draw = |r: &mut Gpu2dRenderer<Probe>, count: u16| {
            {
                let mut ctx = r.begin_frame().expect("begin");
                for _ in 0..count {
                    ctx.draw_round_rect(Rect::new(0.0, 0.0, 20.0, 20.0), 3.0, &Paint::new())
                        .expect("round rect");
                    ctx.draw_texture(
                        texture,
                        Rect::new(0.0, 0.0, 1.0, 1.0),
                        Rect::new(2.0, 2.0, 4.0, 4.0),
                    )
                    .expect("texture");
                }
            }
            r.end_frame().expect("layered frame");
        };
        draw(&mut r, 2);
        assert_eq!(r.layers.rasterizers.len(), 2);
        let old_image = Arc::downgrade(&r.layers.images[1].as_ref().expect("last layer").0.data);
        draw(&mut r, 1);
        assert_eq!(r.layers.rasterizers.len(), 1);
        assert_eq!(r.layers.images.len(), 1);
        assert!(
            old_image.upgrade().is_none(),
            "unused layer pixels should not remain cached"
        );
    }

    #[test]
    fn shrinking_a_cpu_fallback_frame_releases_pixel_conversion_capacity() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                ..GpuFeatures::ALL
            },
        );
        let draw = |r: &mut Gpu2dRenderer<Probe>| {
            {
                r.begin_frame()
                    .expect("begin")
                    .draw_round_rect(Rect::new(0.0, 0.0, 20.0, 20.0), 3.0, &Paint::new())
                    .expect("round rect");
            }
            r.end_frame().expect("fallback frame");
        };
        r.resize(2048, 1024).expect("large resize");
        draw(&mut r);
        assert!(r.cpu_rgba.capacity() >= 8 << 20);
        r.resize(128, 128).expect("shrink");
        draw(&mut r);
        assert_eq!(r.cpu_rgba.len(), 128 * 128 * 4);
        assert!(r.cpu_rgba.capacity() <= 2 * r.cpu_rgba.len());
    }

    #[test]
    fn a_frame_the_backend_cannot_draw_goes_through_the_cpu() {
        let no_rounding = GpuFeatures {
            rounded_rects: false,
            ..GpuFeatures::ALL
        };
        let mut r = with_features(FrameOutcome::Presented, no_rounding);
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(r.backend().drawn, 0, "nothing is handed over half drawn");
        assert_eq!(
            r.backend().pixels,
            vec![(100, 50, PixelFormat::Rgba8, [220, 20, 60, 255])]
        );
        assert!(r.last_frame_missing().rounded_rects);
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Unchanged);
        assert_eq!(r.backend().pixels.len(), 1);
    }

    #[test]
    fn a_backend_taking_bgra_is_handed_the_cpu_frame_as_it_is() {
        for accepts_bgra in [false, true] {
            let mut r = with_features(
                FrameOutcome::Presented,
                GpuFeatures {
                    rounded_rects: false,
                    ..GpuFeatures::ALL
                },
            );
            r.backend_mut().accepts_bgra = accepts_bgra;
            assert_eq!(rounded_frame(&mut r), FrameOutcome::Presented);
            let bgra = r
                .cpu
                .as_ref()
                .and_then(CpuRasterizer::frame_output)
                .expect("cpu frame")
                .bytes()
                .to_vec();
            let sent = &r.backend().last;
            if accepts_bgra {
                assert_eq!(r.backend().pixels[0].2, PixelFormat::Bgra8);
                assert_eq!(sent, &bgra);
                assert_eq!(r.backend().pixels[0].3, [60, 20, 220, 255]);
            } else {
                assert_eq!(r.backend().pixels[0].2, PixelFormat::Rgba8);
                let rgba: Vec<u8> = bgra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|&[b, g, red, a]| [red, g, b, a])
                    .collect();
                assert_eq!(sent, &rgba);
                assert_eq!(r.backend().pixels[0].3, [220, 20, 60, 255]);
            }
        }
    }

    fn info(width: u32, height: u32, scale_factor: f32) -> SurfaceInfo {
        SurfaceInfo {
            width,
            height,
            scale_factor,
            pixels: None,
        }
    }

    #[test]
    fn a_scale_change_alone_resizes_the_surface() {
        let mut r = renderer(FrameOutcome::Presented);
        r.configure(info(100, 50, 2.0)).expect("configure");
        assert_eq!(r.backend().resized, vec![(200, 100)]);
        r.configure(info(100, 50, 2.0)).expect("configure");
        assert_eq!(r.backend().resized.len(), 1);
    }

    #[test]
    fn no_size_suspends_until_there_is_one() {
        let mut r = renderer(FrameOutcome::Presented);
        r.configure(info(0, 50, 1.0)).expect("configure");
        drop(r.begin_frame().expect("begin"));
        assert_eq!(r.end_frame().expect("end"), FrameOutcome::Suspended);
        assert!(r.backend().resized.is_empty());
        r.configure(info(80, 50, 1.0)).expect("configure");
        drop(r.begin_frame().expect("begin"));
        assert_eq!(r.end_frame().expect("end"), FrameOutcome::Presented);
    }

    #[test]
    fn cpu_presentation_device_loss_requests_recreation_and_does_not_skip_retry() {
        let mut r = with_features(FrameOutcome::Presented, GpuFeatures::NONE);
        r.backend_mut().pixels_device_lost = true;
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Recreate);
        assert!(!r.last_on_cpu);
        r.backend_mut().pixels_device_lost = false;
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(
            r.backend().pixels,
            vec![(100, 50, PixelFormat::Rgba8, [220, 20, 60, 255])]
        );
    }

    #[test]
    fn refused_cpu_frames_are_presented_again_until_they_reach_the_surface() {
        let mut r = with_features(FrameOutcome::Retry, GpuFeatures::NONE);
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Retry);
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Retry);
        r.backend_mut().outcome = FrameOutcome::Presented;
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(rounded_frame(&mut r), FrameOutcome::Unchanged);
        assert_eq!(
            r.backend().pixels,
            vec![(100, 50, PixelFormat::Rgba8, [220, 20, 60, 255]); 3]
        );
    }

    #[test]
    fn clearing_a_texture_before_cpu_fallback_does_not_bind_it_or_keep_layers() {
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                rounded_rects: false,
                ..GpuFeatures::ALL
            },
        );
        let texture = GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, 0),
            index: 9,
            generation: 0,
            width: 4,
            height: 4,
        };
        {
            let mut ctx = r.begin_frame().expect("begin");
            ctx.draw_texture(
                texture,
                Rect::new(0.0, 0.0, 1.0, 1.0),
                Rect::new(0.0, 0.0, 4.0, 4.0),
            )
            .expect("texture");
            ctx.clear(Color::rgb(10, 20, 30)).expect("clear");
            ctx.draw_round_rect(
                Rect::new(0.0, 0.0, 100.0, 50.0),
                3.0,
                &Paint::new().color(Color::rgb(220, 20, 60)),
            )
            .expect("fallback");
        }
        assert_eq!(r.end_frame().expect("end"), FrameOutcome::Presented);
        assert_eq!(r.backend().bound, 0);
        assert!(r.layers.rasterizers.is_empty());
        assert_eq!(
            r.backend().pixels,
            vec![(100, 50, PixelFormat::Rgba8, [220, 20, 60, 255])]
        );
    }

    fn rect_frame(r: &mut Gpu2dRenderer<Probe>, width: f32) -> FrameOutcome {
        {
            let mut ctx = r.begin_frame().expect("begin");
            ctx.draw_rect(Rect::new(0.0, 0.0, width, 10.0), &Paint::new())
                .expect("rect");
        }
        r.end_frame().expect("end")
    }

    /// A black clear, half white over the middle, and a rounded corner the backend may lack.
    fn half_white_frame(r: &mut Gpu2dRenderer<Probe>) -> FrameOutcome {
        {
            let mut ctx = r.begin_frame().expect("begin");
            ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
            let half = Paint::new().color(Color::rgba(255, 255, 255, 128));
            ctx.draw_rect(Rect::new(30.0, 10.0, 40.0, 30.0), &half)
                .expect("rect");
            let red = Paint::new().color(Color::rgb(255, 0, 0));
            ctx.draw_round_rect(Rect::new(1.0, 1.0, 6.0, 6.0), 2.0, &red)
                .expect("round");
        }
        r.end_frame().expect("end")
    }

    fn no_rounding_renderer() -> Gpu2dRenderer<Probe> {
        let features = GpuFeatures {
            rounded_rects: false,
            ..GpuFeatures::ALL
        };
        with_features(FrameOutcome::Presented, features)
    }

    #[test]
    fn cpu_frames_mix_in_the_blend_space_asked_for() {
        let mut r = no_rounding_renderer();
        r.set_blend_space(BlendSpace::Srgb);
        assert_eq!(half_white_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(r.backend().pixels[0].3[0], 128);
        // a change after frames were drawn reaches the CPU rasterizer too
        let mut r = no_rounding_renderer();
        half_white_frame(&mut r);
        assert_ne!(r.backend().pixels[0].3[0], 128, "linear by default");
        r.set_blend_space(BlendSpace::Srgb);
        assert_eq!(half_white_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(r.backend().pixels[1].3[0], 128);
    }

    #[test]
    fn a_remade_target_gets_the_unchanged_cpu_frame_again() {
        let mut r = no_rounding_renderer();
        r.backend_mut().remakes_target = true;
        half_white_frame(&mut r);
        r.set_blend_space(BlendSpace::Srgb);
        assert_eq!(half_white_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(r.backend().pixels.len(), 2);
        // the same space again changes nothing
        r.set_blend_space(BlendSpace::Srgb);
        assert_eq!(half_white_frame(&mut r), FrameOutcome::Presented);
        assert_eq!(half_white_frame(&mut r), FrameOutcome::Unchanged);
    }

    /// A black clear and an 8 by 8 square at `x`, for a backend that keeps its frame.
    fn square_frame(r: &mut Gpu2dRenderer<Probe>, x: f32) -> FrameOutcome {
        {
            let mut ctx = r.begin_frame().expect("begin");
            ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
            let white = Paint::new().color(Color::rgb(255, 255, 255));
            ctx.draw_rect(Rect::new(x, 10.0, 8.0, 8.0), &white)
                .expect("rect");
        }
        r.end_frame().expect("end")
    }

    #[test]
    fn last_redraw_is_empty_when_nothing_was_presented() {
        let mut r = renderer(FrameOutcome::Presented);
        r.backend_mut().keeps_frame = true;
        square_frame(&mut r, 30.0);
        assert_eq!(square_frame(&mut r, 32.0), FrameOutcome::Presented);
        assert_eq!(r.last_redraw().len(), 2);
        assert_eq!(square_frame(&mut r, 32.0), FrameOutcome::Unchanged);
        assert!(r.last_redraw().is_empty());
        assert_eq!(square_frame(&mut r, 34.0), FrameOutcome::Presented);
        assert!(!r.last_redraw().is_empty());
        r.configure(info(0, 50, 1.0)).expect("configure");
        assert_eq!(square_frame(&mut r, 34.0), FrameOutcome::Suspended);
        assert!(r.last_redraw().is_empty());
    }

    #[test]
    fn a_share_of_zero_always_redraws_whole() {
        let mut r = renderer(FrameOutcome::Presented);
        r.backend_mut().keeps_frame = true;
        r.set_damage_share_limit(0.0);
        square_frame(&mut r, 300.0);
        square_frame(&mut r, 320.0);
        assert!(r.last_redraw().is_empty(), "damage outside has no area");
        square_frame(&mut r, 30.0);
        square_frame(&mut r, 32.0);
        assert!(r.last_redraw().is_empty());
    }

    #[test]
    fn cache_limits_and_stats_are_available_through_the_renderer_trait() {
        let mut renderer = renderer(FrameOutcome::Presented);
        let limits = GpuCacheLimits {
            max_textures: 7,
            max_bytes: 8192,
        };
        let renderer: &mut dyn Renderer = &mut renderer;
        renderer.set_gpu_cache_limits(limits);
        let stats = renderer.gpu_cache_stats().expect("GPU stats");
        assert_eq!(stats.limits, limits);
        assert_eq!((stats.textures, stats.bytes), (0, 0));
        assert!(CpuRasterizer::new(1, 1).gpu_cache_stats().is_none());
    }

    #[cfg(feature = "std")] // times read zero without a clock
    #[test]
    #[allow(clippy::cognitive_complexity)] // Exercise the timer's complete frame lifecycle.
    fn frame_timers_are_opt_in_and_clear_on_skipped_and_failed_frames() {
        let mut r = renderer(FrameOutcome::Presented);
        rect_frame(&mut r, 10.0);
        assert!(r.gpu_frame_timings().is_none());
        Renderer::set_gpu_timing_enabled(&mut r, true);
        assert!(Renderer::gpu_frame_timings(&r).is_none());
        rect_frame(&mut r, 20.0);
        let timings = Renderer::gpu_frame_timings(&r).expect("timed GPU frame");
        assert_eq!(timings.cpu, Duration::ZERO);
        assert_eq!(rect_frame(&mut r, 20.0), FrameOutcome::Unchanged);
        assert_eq!(
            r.gpu_frame_timings(),
            Some(GpuFrameTimings::default()),
            "skipped frame has no stale sample"
        );
        r.set_gpu_timing_enabled(false);
        rect_frame(&mut r, 30.0);
        assert!(r.gpu_frame_timings().is_none());

        let mut cpu = with_features(FrameOutcome::Presented, GpuFeatures::NONE);
        cpu.set_gpu_timing_enabled(true);
        cpu.backend_mut().pixels_device_lost = true;
        assert_eq!(rounded_frame(&mut cpu), FrameOutcome::Recreate);
        let timings = cpu
            .gpu_frame_timings()
            .expect("failed presentation is timed");
        assert_eq!(timings.resolve, Duration::ZERO);
        cpu.backend_mut().pixels_device_lost = false;
        assert_eq!(rounded_frame(&mut cpu), FrameOutcome::Presented);
        assert!(cpu.gpu_frame_timings().is_some());
    }

    #[test]
    fn an_identical_frame_is_not_submitted_again() {
        let mut r = renderer(FrameOutcome::Presented);
        assert_eq!(rect_frame(&mut r, 20.0), FrameOutcome::Presented);
        assert_eq!(rect_frame(&mut r, 20.0), FrameOutcome::Unchanged);
        assert_eq!(r.backend().drawn, 1);
        assert_eq!(rect_frame(&mut r, 30.0), FrameOutcome::Presented);
        assert_eq!(r.backend().drawn, 2);
        r.configure(info(80, 50, 1.0)).expect("configure");
        assert_eq!(rect_frame(&mut r, 30.0), FrameOutcome::Presented);
        assert_eq!(rect_frame(&mut r, 30.0), FrameOutcome::Unchanged);
        assert_eq!(r.backend().drawn, 3);
    }

    #[test]
    fn a_frame_the_surface_refused_is_presented_again() {
        let mut r = renderer(FrameOutcome::Retry);
        assert_eq!(rect_frame(&mut r, 20.0), FrameOutcome::Retry);
        r.backend_mut().outcome = FrameOutcome::Presented;
        assert_eq!(rect_frame(&mut r, 20.0), FrameOutcome::Presented);
        assert_eq!(rect_frame(&mut r, 20.0), FrameOutcome::Unchanged);
    }

    #[test]
    fn a_texture_is_bound_once_per_handle_and_generation() {
        let texture = |generation: u32| GpuTexture {
            #[cfg(feature = "zengpu")]
            handle: TextureHandle::from_parts(9, generation),
            index: 9,
            generation,
            width: 4,
            height: 4,
        };
        let mut r = with_features(
            FrameOutcome::Presented,
            GpuFeatures {
                textures: true,
                ..GpuFeatures::ALL
            },
        );
        let draw = |r: &mut Gpu2dRenderer<Probe>, texture: GpuTexture| {
            {
                let mut ctx = r.begin_frame().expect("begin");
                for _ in 0..2 {
                    ctx.draw_texture(
                        texture,
                        Rect::new(0.0, 0.0, 1.0, 1.0),
                        Rect::new(0.0, 0.0, 4.0, 4.0),
                    )
                    .expect("texture");
                }
            }
            r.end_frame().expect("end")
        };
        draw(&mut r, texture(0));
        assert_eq!(r.backend().bound, 1);
        draw(&mut r, texture(0));
        assert_eq!(r.backend().bound, 1, "a known handle keeps its slot");
        draw(&mut r, texture(1));
        assert_eq!(r.backend().bound, 2, "a reused index binds again");
    }

    #[test]
    fn a_layer_image_is_rgba_of_what_the_layer_drew() {
        let mut layer = CpuRasterizer::new(2, 2);
        layer.configure(info(2, 2, 1.0)).expect("configure");
        let mut list = DisplayList::new();
        {
            let mut ctx = RecordingContext::new(&mut list, 2, 2);
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 2.0, 2.0),
                &Paint::new().color(Color::rgb(220, 20, 60)),
            )
            .expect("rect");
        }
        layer.render_recorded(&mut list).expect("render");
        let (image, _) = layer_image(&layer, &list).expect("image");
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(image.data.len(), 2 * 2 * 4);
        assert_eq!(&image.data[..4], &[220, 20, 60, 255]);
    }

    #[test]
    fn a_layer_image_crops_to_what_the_layer_drew() {
        let mut layer = CpuRasterizer::new(100, 80);
        layer.configure(info(100, 80, 1.0)).expect("configure");
        let mut list = DisplayList::new();
        {
            let mut ctx = RecordingContext::new(&mut list, 100, 80);
            ctx.clear(Color::rgba(0, 0, 0, 0)).expect("clear");
            ctx.draw_rect(
                Rect::new(40.0, 30.0, 10.0, 10.0),
                &Paint::new().color(Color::rgb(220, 20, 60)),
            )
            .expect("rect");
        }
        layer.render_recorded(&mut list).expect("render");
        let (image, at) = layer_image(&layer, &list).expect("image");
        assert_eq!(at, Rect::new(37.0, 27.0, 16.0, 16.0));
        assert_eq!((image.width, image.height), (16, 16));
        let inside = (3 + 3 * 16) * 4;
        assert_eq!(&image.data[inside..inside + 4], &[220, 20, 60, 255]);
        assert_eq!(image.data[3], 0, "the pad stays clear");
    }

    #[test]
    fn trim_memory_drops_the_cpu_rasterizer_when_the_gpu_presents() {
        let mut r = renderer(FrameOutcome::Presented);
        r.cpu = Some(CpuRasterizer::new(4, 4));
        r.last_on_cpu = false;
        r.trim_memory();
        assert!(r.cpu.is_none());
        r.cpu = Some(CpuRasterizer::new(4, 4));
        r.last_on_cpu = true;
        r.trim_memory();
        assert!(r.cpu.is_some(), "its frame is on screen");
    }

    /// Draws `picks` of `images` as one frame, which must be presented.
    fn draw_images(r: &mut Gpu2dRenderer<Probe>, images: &[Image], picks: &[usize]) {
        {
            let mut ctx = r.begin_frame().expect("begin");
            for &i in picks {
                ctx.draw_image(&images[i], Point::new(0.0, 0.0))
                    .expect("image");
            }
        }
        let outcome = r.end_frame().expect("end");
        assert!(matches!(outcome, FrameOutcome::Presented));
    }

    #[test]
    fn trim_memory_keeps_the_last_frame_and_the_next_one_uploads_what_it_draws() {
        let mut r = renderer(FrameOutcome::Presented);
        let images = [
            Image::new(1, 1, vec![255; 4]),
            Image::new(1, 1, vec![0, 0, 255, 255]),
            Image::new(1, 1, vec![0, 255, 0, 255]),
        ];
        draw_images(&mut r, &images, &[0, 1, 2]);
        assert_eq!(r.backend().uploads, 3);
        assert!(r.frame_plan.images.capacity() > 0);
        r.trim_memory();
        assert_eq!(r.frame_plan.images.capacity(), 0);
        assert_eq!(r.batches.images.capacity(), 0);
        assert_eq!(r.backend().evicted, 0, "the last frame's textures stay");

        draw_images(&mut r, &images, &[0]);
        assert_eq!(r.backend().uploads, 3, "a cache hit");
        r.trim_memory();
        assert_eq!(
            r.backend().evicted,
            2,
            "images 1 and 2 were not in the last frame"
        );

        let drawn = r.backend().drawn;
        draw_images(&mut r, &images, &[1]);
        assert_eq!(r.backend().uploads, 4, "image 1 is uploaded again");
        assert_eq!(r.backend().drawn, drawn + 1);
    }
}
