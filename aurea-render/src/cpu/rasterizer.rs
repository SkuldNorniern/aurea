//! [`CpuRasterizer`]: draws a display list into a pixel buffer on the CPU. Each frame repaints
//! only the tiles that changed.

use crate::clock::Instant;
use crate::cpu::bands::{BAND_MIN_PIXELS, BandScratch, FramePlan, MAX_BANDS, draw_bands};
use crate::cpu::counters::{FrameCounters, Tally};
use crate::cpu::damage::{FrameDamage, diff, is_known_bounds, mark_occluded, resolve_frame_damage};
use crate::cpu::pool;
use crate::cpu::raster::effect;
use crate::cpu::raster::image::ImageScratch;
use crate::cpu::tiles::{
    mark_tile_range_dirty, tile_grid_dims, tile_range, union_dirty_tile_rects,
};
use crate::memory::smaller_buffer;
use crate::recording::{RecordingContext, release_baked};
use crate::renderer::{DrawingContext, FrameOutcome, FrameOutput, Renderer};
use crate::scene::display_list::{CacheKey, DisplayItem, DisplayList};
use crate::surface::{Surface, SurfaceInfo};
use crate::surface::{frame_len, scale_or_one};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use aurea_foundation::FastHasher;
use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::geometry::size::Size;
use aurea_raster::paint::color::Color;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::blend::BlendSpace;
use aurea_raster::raster::fill::PathScratch;
use core::hash::Hash;
use core::mem;

#[cfg(test)]
use crate::cpu::damage::*;
#[cfg(test)]
use crate::cpu::tiles::*;

/// Start and multiplier of the per-tile fold of item hashes in draw order.
const TILE_HASH_SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const TILE_HASH_MUL: u64 = 0xBF58_476D_1CE4_E5B9;

/// An item's cache key and bounds as one hash, for the tile fold.
fn item_hash(item: &DisplayItem) -> u64 {
    let mut h = FastHasher::default();
    item.cache_key.0.hash(&mut h);
    let b = item.bounds;
    for v in [b.x, b.y, b.width, b.height] {
        v.to_bits().hash(&mut h);
    }
    h.finish_mixed()
}

/// An offscreen frame from [`CpuRasterizer::draw_offscreen`]: RGBA8 bytes, rows top to bottom,
/// in physical pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RgbaPixels {
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    /// `width * height * 4` bytes, straight (not premultiplied) alpha.
    pub rgba: Vec<u8>,
}

/// CPU software rasterizer, drawing into a buffer of `0xAARRGGBB` pixels.
///
/// Drive it through [`Renderer`]: configure a size, then begin and end frames.
/// For a one-off image, use [`draw_offscreen`](Self::draw_offscreen).
pub struct CpuRasterizer {
    frame_buffer: Vec<u32>,
    width: u32,
    height: u32,
    logical_width: u32,
    logical_height: u32,
    scale_factor: f32,
    display_list: DisplayList,
    /// Damage the caller named for the next frame, in device pixels.
    pending_damage: Option<Rect>,
    history: History,
    scratch: Scratch,
    has_frame: bool,
    counting: bool,
    counters: Option<FrameCounters>,
    threads: Option<usize>,
    band_min: usize,
    blend_space: BlendSpace,
}

/// What the last frame drew, which the next one's damage is found against.
#[derive(Default)]
struct History {
    items: Vec<(CacheKey, Rect)>,
    tile_hashes: Vec<u64>,
    /// The device-pixel area the last frame repainted.
    damage: Option<Rect>,
}

impl History {
    /// Forgets the last frame, so the next draws whole; keeps the storage.
    fn forget(&mut self) {
        self.items.clear();
        self.tile_hashes.clear();
        self.damage = None;
    }

    /// Keeps the items a frame drew, to find the next frame's damage against.
    fn remember(&mut self, items: &[DisplayItem]) {
        self.items.clear();
        self.items
            .extend(items.iter().map(|item| (item.cache_key, item.bounds)));
    }
}

/// Buffers a frame works in, kept between frames to save regrowing them.
#[derive(Default)]
struct Scratch {
    path: PathScratch,
    row: ImageScratch,
    dirty: Vec<bool>,
    hashers: Vec<u64>,
    covered: Vec<bool>,
    occluded: Vec<bool>,
    under_clear: Vec<bool>,
    /// For the bands past the first, which draw on threads of their own.
    bands: Vec<BandScratch>,
}

impl CpuRasterizer {
    /// A rasterizer for a `width` by `height` frame, at scale 1. Call
    /// [`Renderer::configure`] to set another size or scale.
    ///
    /// ```
    /// use aurea_render::{CpuRasterizer, Renderer, SurfaceInfo};
    ///
    /// let mut renderer = CpuRasterizer::with_size((0, 0));
    /// renderer.configure(SurfaceInfo::with_size((320, 200), 2.0))?;
    /// assert_eq!(renderer.pixel_size(), (640, 400));
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    ///
    /// A size past 16384 by 16384 pixels in all gets no buffer, and drawing a frame fails.
    pub fn with_size(size: impl Into<Size<u32>>) -> Self {
        let Size { width, height } = size.into();
        Self {
            frame_buffer: match frame_len((width, height)) {
                Ok(len) => vec![0u32; len],
                Err(_) => Vec::new(),
            },
            width,
            height,
            logical_width: width,
            logical_height: height,
            scale_factor: 1.0,
            display_list: DisplayList::new(),
            pending_damage: None,
            history: History::default(),
            scratch: Scratch::default(),
            has_frame: false,
            counting: false,
            counters: None,
            threads: None,
            band_min: BAND_MIN_PIXELS,
            blend_space: BlendSpace::default(),
        }
    }

    /// Old name of [`with_size`](Self::with_size).
    #[deprecated(since = "0.2.0", note = "use `with_size`")]
    pub fn new(width: u32, height: u32) -> Self {
        Self::with_size((width, height))
    }

    /// Frees scratch the next frame regrows: fill, image and clip buffers, the band buffers, and
    /// this thread's gradient ramp and stroke buffers. The frame buffer and the state frame
    /// damage compares against stay. The band threads end too, with their thread-local buffers;
    /// the next frame that wants them starts them again.
    pub fn trim_memory(&mut self) {
        self.display_list.trim_memory();
        release_baked();
        self.scratch = Scratch::default();
        pool::release();
    }

    /// Frees the drawn frame and every buffer the next frame regrows, for when nothing shows it,
    /// such as a minimized window. The next frame allocates again and draws whole. Drop any
    /// borrow from [`Renderer::frame_output`] before calling this.
    ///
    /// ```
    /// use aurea_render::{Color, CpuRasterizer, Renderer, Surface, SurfaceInfo};
    ///
    /// let mut renderer = CpuRasterizer::with_size((0, 0));
    /// renderer.init(Surface::Cpu, SurfaceInfo::with_size((4, 4), 1.0))?;
    /// renderer.begin_frame()?.clear(Color::rgb(255, 0, 0))?;
    /// renderer.end_frame()?;
    /// assert!(renderer.frame_output().is_some());
    ///
    /// renderer.release_frame();
    /// assert!(renderer.frame_output().is_none());
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn release_frame(&mut self) {
        self.trim_memory();
        self.frame_buffer = Vec::new();
        self.has_frame = false;
        self.pending_damage = None;
        self.history = History::default();
    }

    /// Caps the threads a frame draws on; `None` uses the machine's cores, up to 8, and 1 draws
    /// on the caller's thread only. Each thread draws whole rows, items in their order, so the
    /// pixels are the same either way.
    pub fn set_threads(&mut self, threads: Option<usize>) {
        self.threads = threads.map(|n| n.max(1));
        if threads == Some(1) {
            self.scratch.bands = Vec::new();
        }
    }

    /// How many row bands to draw `clip` in: one when counting, which times items one by one.
    fn band_count(&self, clip: ClipBox) -> usize {
        if self.counting || clip.is_empty() {
            return 1;
        }
        let threads = self.threads.unwrap_or_else(|| pool::cores().min(MAX_BANDS));
        let (w, h) = ((clip.x1 - clip.x0) as usize, (clip.y1 - clip.y0) as usize);
        threads.min(w * h / self.band_min.max(1)).min(h).max(1)
    }

    /// The space the frame's colours are mixed in: [`BlendSpace::default`], linear light, as
    /// ZenGPU blends on an sRGB target; sRGB mixes the stored values, as the wgpu backend does.
    /// Takes effect on the next frame.
    ///
    /// ```
    /// use aurea_render::{
    ///     BlendSpace, Color, CpuRasterizer, Paint, Rect, Renderer, Surface, SurfaceInfo,
    /// };
    ///
    /// let mut renderer = CpuRasterizer::with_size((0, 0));
    /// renderer.init(Surface::Cpu, SurfaceInfo::with_size((1, 1), 1.0))?;
    /// renderer.set_blend_space(BlendSpace::Srgb);
    /// let mut ctx = renderer.begin_frame()?;
    /// ctx.clear(Color::rgb(0, 0, 0))?;
    /// let half = Paint::new().color(Color::rgba(255, 255, 255, 128));
    /// ctx.draw_rect(Rect::new(0.0, 0.0, 1.0, 1.0), &half)?;
    /// drop(ctx);
    /// renderer.end_frame()?;
    /// assert_eq!(renderer.pixels()[0] & 0xFF, 128);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn set_blend_space(&mut self, space: BlendSpace) {
        self.blend_space = space;
    }

    /// Turns per-frame counters on or off. Turning them off drops the stored counters.
    pub fn set_counting(&mut self, on: bool) {
        self.counting = on;
        if !on {
            self.counters = None;
        }
    }

    /// The last `end_frame`'s counters; `None` while counting is off or before one ran.
    pub fn frame_counters(&self) -> Option<&FrameCounters> {
        self.counters.as_ref()
    }

    /// The last frame's pixels as [`FrameOutput`] describes them: `0xAARRGGBB` words, sRGB,
    /// straight alpha, rows top to bottom.
    pub fn pixels(&self) -> &[u32] {
        &self.frame_buffer
    }

    /// Draws `draw` on a transparent canvas of `size` logical pixels at `scale`, and returns
    /// the physical pixels as straight RGBA8.
    ///
    /// ```
    /// use aurea_render::{Color, CpuRasterizer};
    ///
    /// let image = CpuRasterizer::offscreen((4, 2), 1.0, |ctx| {
    ///     ctx.clear(Color::rgba(255, 0, 0, 255))
    /// })?;
    /// assert_eq!((image.width, image.height), (4, 2));
    /// assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    ///
    /// Fails past 16384 by 16384 device pixels in all.
    pub fn offscreen(
        size: impl Into<Size<u32>>,
        scale: f32,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<RgbaPixels> {
        Self::offscreen_in(BlendSpace::default(), size, scale, draw)
    }

    /// Old name of [`offscreen`](Self::offscreen).
    #[deprecated(since = "0.2.0", note = "use `offscreen`")]
    pub fn draw_offscreen(
        width: u32,
        height: u32,
        scale: f32,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<RgbaPixels> {
        Self::offscreen((width, height), scale, draw)
    }

    /// Old name of [`offscreen_in`](Self::offscreen_in).
    #[deprecated(since = "0.2.0", note = "use `offscreen_in`")]
    pub fn draw_offscreen_in(
        space: BlendSpace,
        width: u32,
        height: u32,
        scale: f32,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<RgbaPixels> {
        Self::offscreen_in(space, (width, height), scale, draw)
    }

    /// [`offscreen`](Self::offscreen) mixing colours in `space`. The plain call uses
    /// [`BlendSpace::default`], the same as a new rasterizer or canvas.
    ///
    /// ```
    /// use aurea_render::{BlendSpace, Color, CpuRasterizer, Paint, Rect};
    ///
    /// let image = CpuRasterizer::offscreen_in(BlendSpace::Srgb, (1, 1), 1.0, |ctx| {
    ///     ctx.clear(Color::rgb(0, 0, 0))?;
    ///     let half = Paint::new().color(Color::rgba(255, 255, 255, 128));
    ///     ctx.draw_rect(Rect::new(0.0, 0.0, 1.0, 1.0), &half)
    /// })?;
    /// assert_eq!(image.rgba[0], 128);
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn offscreen_in(
        space: BlendSpace,
        size: impl Into<Size<u32>>,
        scale: f32,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<RgbaPixels> {
        let mut r = Self::with_size((0, 0));
        r.set_blend_space(space);
        r.configure(SurfaceInfo::with_size(size, scale))?;
        {
            let mut ctx = r.begin_frame()?;
            ctx.clear(Color::rgba(0, 0, 0, 0))?;
            draw(ctx.as_mut())?;
        }
        r.end_frame()?;
        let Size { width, height } = r.pixel_size();
        let mut rgba = vec![0u8; r.pixels().len() * 4];
        for (out, &word) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(r.pixels()) {
            let [a, red, green, blue] = word.to_be_bytes();
            *out = [red, green, blue, a];
        }
        Ok(RgbaPixels {
            width,
            height,
            rgba,
        })
    }

    /// The frame buffer as a raw pointer, its length in bytes, and its size in pixels. The
    /// pointer stays valid until the buffer is resized or released, or the rasterizer drops.
    pub fn get_buffer(&self) -> (*const u8, usize, u32, u32) {
        (
            self.frame_buffer.as_ptr() as *const u8,
            self.frame_buffer.len() * 4,
            self.width,
            self.height,
        )
    }

    /// The display list of the current or last frame.
    pub fn display_list(&self) -> &DisplayList {
        &self.display_list
    }

    /// The size it draws at, in logical pixels.
    pub fn logical_size(&self) -> Size<u32> {
        Size::new(self.logical_width, self.logical_height)
    }

    /// The buffer's size, in device pixels.
    pub fn pixel_size(&self) -> Size<u32> {
        Size::new(self.width, self.height)
    }

    /// Physical pixels per logical one.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    pub(crate) fn render_recorded(&mut self, list: &mut DisplayList) -> AureaResult<FrameOutcome> {
        mem::swap(&mut self.display_list, list);
        let outcome = self.end_frame();
        mem::swap(&mut self.display_list, list);
        outcome
    }

    /// What changed since the last frame.
    fn diff_damage(&self) -> FrameDamage {
        diff(self.display_list.items(), &self.history.items)
    }

    fn compute_dirty_tiles(
        &mut self,
        damage: Option<Rect>,
        forced: Option<Rect>,
        tiles_x: u32,
        tiles_y: u32,
    ) -> Vec<bool> {
        let tile_count = (tiles_x * tiles_y) as usize;
        if self.history.tile_hashes.len() != tile_count {
            self.history.tile_hashes = vec![0u64; tile_count];
        }

        let mut dirty = mem::take(&mut self.scratch.dirty);
        dirty.clear();
        dirty.resize(tile_count, false);

        let range = match damage {
            Some(rect) => tile_range(rect, tiles_x, tiles_y),
            None => (0, 0, tiles_x, tiles_y),
        };
        self.refine_tile_hashes(range, (tiles_x, tiles_y), &mut dirty);

        if damage.is_none() {
            dirty.fill(true);
        }
        if let Some(rect) = forced {
            mark_tile_range_dirty(rect, tiles_x, tiles_y, &mut dirty);
        }
        dirty
    }

    fn refine_tile_hashes(
        &mut self,
        (tx0, ty0, tx1, ty1): (u32, u32, u32, u32),
        (tiles_x, tiles_y): (u32, u32),
        dirty: &mut [bool],
    ) {
        if tx0 >= tx1 || ty0 >= ty1 {
            return;
        }
        let range_w = (tx1 - tx0) as usize;
        let mut tiles = mem::take(&mut self.scratch.hashers);
        tiles.clear();
        tiles.resize(range_w * (ty1 - ty0) as usize, TILE_HASH_SEED);

        for item in self.display_list.items() {
            if !is_known_bounds(item.bounds) {
                continue;
            }
            let (itx0, ity0, itx1, ity1) = tile_range(item.bounds, tiles_x, tiles_y);
            let lo_x = itx0.max(tx0);
            let hi_x = itx1.min(tx1);
            let lo_y = ity0.max(ty0);
            let hi_y = ity1.min(ty1);
            if lo_x >= hi_x || lo_y >= hi_y {
                continue;
            }
            // Hashed once, then folded into each tile it covers, in draw order.
            let item_hash = item_hash(item);
            for ty in lo_y..hi_y {
                let row = (ty - ty0) as usize * range_w;
                for tile in &mut tiles[row + (lo_x - tx0) as usize..row + (hi_x - tx0) as usize] {
                    *tile = (tile.rotate_left(23) ^ item_hash).wrapping_mul(TILE_HASH_MUL);
                }
            }
        }

        for ty in ty0..ty1 {
            for tx in tx0..tx1 {
                let new_hash = tiles[(ty - ty0) as usize * range_w + (tx - tx0) as usize];
                let idx = (ty * tiles_x + tx) as usize;
                if new_hash != self.history.tile_hashes[idx] {
                    dirty[idx] = true;
                }
                self.history.tile_hashes[idx] = new_hash;
            }
        }
        self.scratch.hashers = tiles;
    }

    fn resize_buffer(&mut self, info: &SurfaceInfo) -> AureaResult<()> {
        let (lw, lh) = (info.width, info.height);
        let scale = scale_or_one(info.scale_factor);
        let Size {
            width: rw,
            height: rh,
        } = info.pixel_size();
        let new_len = frame_len((rw, rh))?;
        self.frame_buffer
            .try_reserve(new_len.saturating_sub(self.frame_buffer.len()))
            .map_err(|_| AureaError::RenderingFailed)?;
        if let Some(compact) = smaller_buffer(self.frame_buffer.capacity(), new_len) {
            self.frame_buffer = compact;
        }
        self.frame_buffer.clear();
        self.frame_buffer.resize(new_len, 0);
        self.has_frame = false;
        self.logical_width = lw;
        self.logical_height = lh;
        self.width = rw;
        self.height = rh;
        self.scale_factor = scale;
        self.display_list.clear();
        self.pending_damage = None;
        self.history.forget();
        Ok(())
    }
}

impl Renderer for CpuRasterizer {
    fn init(&mut self, _surface: Surface, info: SurfaceInfo) -> AureaResult<()> {
        self.configure(info)
    }

    fn trim_memory(&mut self) {
        Self::trim_memory(self);
    }

    fn release_frame(&mut self) {
        Self::release_frame(self);
    }

    fn set_cpu_threads(&mut self, threads: Option<usize>) {
        self.set_threads(threads);
    }

    fn set_blend_space(&mut self, space: BlendSpace) {
        Self::set_blend_space(self, space);
    }

    fn configure(&mut self, info: SurfaceInfo) -> AureaResult<()> {
        self.resize_buffer(&info)
    }

    fn resize(&mut self, lw: u32, lh: u32) -> AureaResult<()> {
        self.resize_buffer(&SurfaceInfo::with_size((lw, lh), self.scale_factor))
    }

    fn begin_frame(&mut self) -> AureaResult<Box<dyn DrawingContext + '_>> {
        if self.frame_buffer.is_empty() && self.width > 0 && self.height > 0 {
            // The buffer was released, e.g. while hidden. Size it again. This frame draws whole.
            let info = SurfaceInfo::with_size(
                (self.logical_width, self.logical_height),
                self.scale_factor,
            );
            self.resize_buffer(&info)?;
        }
        self.display_list.clear();
        let mut ctx = RecordingContext::new(
            &mut self.display_list,
            self.logical_width,
            self.logical_height,
        );
        ctx.set_scale_factor(self.scale_factor);
        ctx.set_path_clips(true);
        Ok(Box::new(ctx))
    }

    fn end_frame(&mut self) -> AureaResult<FrameOutcome> {
        if !self.counting {
            return self.render_frame(None);
        }
        let started = Instant::now();
        let mut counters = FrameCounters::default();
        let outcome = self.render_frame(Some(&mut counters));
        counters.total = started.elapsed();
        self.counters = Some(counters);
        outcome
    }

    fn frame_output(&self) -> Option<FrameOutput<'_>> {
        if !self.has_frame {
            return None;
        }
        FrameOutput::new(&self.frame_buffer, self.width, self.height)
    }

    fn last_frame_damage(&self) -> Option<Rect> {
        self.history.damage
    }

    fn cleanup(&mut self) {
        self.display_list.clear();
        self.pending_damage = None;
        self.history.forget();
    }

    fn set_damage(&mut self, damage: Option<Rect>) {
        let scale = self.scale_factor;
        self.pending_damage = damage.map(|rect| {
            Rect::new(
                rect.x * scale,
                rect.y * scale,
                rect.width * scale,
                rect.height * scale,
            )
        });
    }

    fn display_list(&self) -> Option<&DisplayList> {
        Some(&self.display_list)
    }

    fn retain_items(&mut self, keep: &mut dyn FnMut(&DisplayItem) -> bool) {
        self.display_list.retain(keep);
    }
}

impl CpuRasterizer {
    fn render_frame(&mut self, counters: Option<&mut FrameCounters>) -> AureaResult<FrameOutcome> {
        let mut tally = Tally(counters);
        tally.set_items(self.display_list.items().len());
        let (bw, bh) = (self.width, self.height);
        let pending = self.pending_damage.take();
        let diff = self.diff_damage();

        let surface = Rect::new(0.0, 0.0, bw as f32, bh as f32);
        let damage = match resolve_frame_damage(pending, diff, bw, bh) {
            Some(Some(r)) if r.is_empty() || !r.intersects(surface) => None,
            damage => damage,
        };
        let Some(damage) = damage else {
            return Ok(self.unchanged());
        };

        let (tiles_x, tiles_y) = tile_grid_dims(bw, bh);
        let mut dirty_tiles = self.compute_dirty_tiles(damage, pending, tiles_x, tiles_y);
        let Some(region) = union_dirty_tile_rects(&dirty_tiles, tiles_x, tiles_y, bw, bh) else {
            self.scratch.dirty = dirty_tiles;
            return Ok(self.unchanged());
        };
        // A backdrop reads around its box. Damage it reads repaints the whole box.
        let region = effect::grow_over(self.display_list.items(), region);
        mark_tile_range_dirty(region, tiles_x, tiles_y, &mut dirty_tiles);
        self.history.damage = Some(region);
        tally.set_dirty_tiles(&dirty_tiles);

        let surface_clip = ClipBox::surface(bw, bh).intersect(region);
        let items = self.display_list.items();
        let mut occluded = mem::take(&mut self.scratch.occluded);
        let last_clear = mark_occluded(
            items,
            (tiles_x, tiles_y, bw, bh),
            &mut self.scratch.covered,
            &mut occluded,
            &mut self.scratch.under_clear,
        );
        let plan = FramePlan {
            items,
            occluded: &occluded,
            dirty: &dirty_tiles,
            under_clear: &self.scratch.under_clear,
            last_clear,
            dims: (tiles_x, tiles_y, bw, bh),
            clip: surface_clip,
            range: 0..0,
            space: self.blend_space,
        };
        let bands = self.band_count(surface_clip);
        // Bands run apart, but a backdrop reads across their edges: draw up to it in bands, then it
        // on the whole frame, then on.
        let mut start = 0;
        loop {
            let backdrop = effect::next_backdrop(items, start);
            let end = backdrop.unwrap_or(items.len());
            let segment = FramePlan {
                range: start..end,
                ..plan.clone()
            };
            if bands <= 1 || backdrop.is_some_and(|at| at == start) {
                segment.draw(
                    &mut Band::whole(&mut self.frame_buffer).in_space(self.blend_space),
                    &mut self.scratch.path,
                    &mut self.scratch.row,
                    &mut tally,
                )?;
            } else {
                self.scratch
                    .bands
                    .resize_with(bands - 1, BandScratch::default);
                let first = (&mut self.scratch.path, &mut self.scratch.row);
                draw_bands(
                    &segment,
                    bands,
                    &mut self.frame_buffer,
                    first,
                    &mut self.scratch.bands,
                )?;
            }
            let Some(at) = backdrop else {
                break;
            };
            let effect = FramePlan {
                range: at..at + 1,
                ..plan.clone()
            };
            effect.draw(
                &mut Band::whole(&mut self.frame_buffer).in_space(self.blend_space),
                &mut self.scratch.path,
                &mut self.scratch.row,
                &mut tally,
            )?;
            start = at + 1;
        }

        self.scratch.occluded = occluded;
        self.scratch.dirty = dirty_tiles;
        self.history.remember(self.display_list.items());
        self.has_frame = true;
        Ok(FrameOutcome::Presented)
    }

    /// A frame that repaints nothing; the next one is found against this one's items.
    fn unchanged(&mut self) -> FrameOutcome {
        self.history.damage = None;
        self.history.remember(self.display_list.items());
        FrameOutcome::Unchanged
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    use crate::cpu::damage::FrameDamage;
    #[cfg(not(feature = "effects"))]
    use crate::effect::Effect;

    use crate::renderer::{FrameOutcome, Renderer};
    use crate::scene::command::DrawCommand;
    use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem};
    use crate::surface::{Surface, SurfaceInfo};
    use crate::types::{Image, Sampling};
    use aurea_raster::geometry::path::Path;
    use aurea_raster::geometry::path::PathCommand;
    use aurea_raster::geometry::point::Point;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::BlendMode;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::color::Color;
    use aurea_raster::paint::gradient::LinearGradient;
    use core::f32::consts::{FRAC_PI_2, FRAC_PI_4};

    fn item(key: u64, bounds: Rect) -> DisplayItem {
        DisplayItem::new(
            DisplayIndex(0),
            CacheKey::from_hash(key),
            bounds,
            false,
            BlendMode::Normal,
            DrawCommand::Clear(Color::rgb(0, 0, 0)),
        )
    }

    #[cfg(not(feature = "effects"))]
    #[test]
    fn a_backdrop_draws_nothing_without_effects() {
        let frame = |glass: bool| {
            let mut r = CpuRasterizer::with_size((200, 200));
            {
                let mut ctx = r.begin_frame().expect("frame");
                ctx.clear(Color::rgb(0, 0, 0)).expect("clear");
                ctx.draw_rect(
                    Rect::new(0.0, 0.0, 100.0, 200.0),
                    &Paint::new().color(Color::rgb(255, 255, 255)),
                )
                .expect("rect");
                if glass {
                    let shape = Path::rounded_rect(Rect::new(50.0, 50.0, 100.0, 100.0), 10.0);
                    let effects = [Effect::Blur(8.0)];
                    ctx.backdrop(&shape, &effects).expect("backdrop");
                }
            }
            r.end_frame().expect("end");
            r.frame_output().expect("out").bytes().to_vec()
        };
        assert!(frame(true) == frame(false));
    }

    #[test]
    fn identical_list_reports_unchanged() {
        let mut r = CpuRasterizer::with_size((100, 100));
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        r.display_list.push(item(1, bounds));
        r.history.items.push((CacheKey::from_hash(1), bounds));

        assert!(matches!(r.diff_damage(), FrameDamage::Unchanged));
    }

    #[test]
    fn a_middle_that_changes_length_damages_only_the_middle() {
        let mut r = CpuRasterizer::with_size((100, 100));
        let rect = |x: f32| Rect::new(x, 0.0, 10.0, 10.0);
        for (key, x) in [(1, 0.0), (2, 20.0), (3, 40.0), (9, 80.0)] {
            r.history.items.push((CacheKey::from_hash(key), rect(x)));
        }
        for (key, x) in [(1, 0.0), (4, 30.0), (9, 80.0)] {
            r.display_list.push(item(key, rect(x)));
        }
        let FrameDamage::Region(damage) = r.diff_damage() else {
            panic!("expected a region");
        };
        assert_eq!(
            damage,
            Rect::new(20.0, 0.0, 30.0, 10.0),
            "the panel after stays clean"
        );
    }

    #[test]
    fn offscreen_changes_skip_presentation_and_update_previous_items() {
        let mut r = CpuRasterizer::with_size((32, 32));
        for step in 0..3 {
            {
                let mut ctx = r.begin_frame().expect("begin");
                ctx.clear(Color::rgb(10, 20, 30)).expect("clear");
                ctx.draw_rect(Rect::new(64.0 + step as f32, 4.0, 2.0, 2.0), &Paint::new())
                    .expect("offscreen rect");
            }
            let expected = if step == 0 {
                FrameOutcome::Presented
            } else {
                FrameOutcome::Unchanged
            };
            assert_eq!(r.end_frame().expect("end"), expected);
            assert!(r.pixels().iter().all(|&pixel| pixel == 0xff0a_141e));
            assert!(matches!(r.diff_damage(), FrameDamage::Unchanged));
        }
    }

    #[test]
    fn moving_a_reflected_bar_clears_its_old_footprint() {
        let spans = [(4.0, 20.0), (8.0, 28.0)];
        let frame = |r: &mut CpuRasterizer, x: f32| {
            {
                let mut ctx = r.begin_frame().expect("begin");
                ctx.clear(Color::rgb(255, 255, 255)).expect("clear");
                ctx.translate(40.0, 0.0).expect("translate");
                ctx.scale(-1.0, 1.0).expect("scale");
                ctx.draw_columns(x, 6.0, &spans, Color::rgb(0, 0, 0))
                    .expect("columns");
            }
            r.end_frame().expect("end");
            r.pixels().to_vec()
        };
        let mut moved = CpuRasterizer::with_size((40, 32));
        frame(&mut moved, 4.0);
        let after = frame(&mut moved, 20.0);
        let fresh = frame(&mut CpuRasterizer::with_size((40, 32)), 20.0);
        assert_eq!(
            after, fresh,
            "the old bars are gone and the new ones are whole"
        );
    }

    #[test]
    fn changed_item_unions_old_and_new_bounds() {
        let mut r = CpuRasterizer::with_size((100, 100));
        let old_bounds = Rect::new(0.0, 0.0, 8.0, 8.0);
        let new_bounds = Rect::new(20.0, 20.0, 8.0, 8.0);
        r.display_list.push(item(2, new_bounds));
        r.history.items.push((CacheKey::from_hash(1), old_bounds));

        match r.diff_damage() {
            FrameDamage::Region(rect) => assert_eq!(rect, Rect::new(0.0, 0.0, 28.0, 28.0)),
            other => panic!("expected Region, got {other:?}"),
        }
    }

    #[test]
    fn unknown_bounds_change_forces_full_damage() {
        let mut r = CpuRasterizer::with_size((100, 100));
        let unknown = Rect::new(0.0, 0.0, 0.0, 0.0);
        r.display_list.push(item(2, unknown));
        r.history.items.push((CacheKey::from_hash(1), unknown));

        assert!(matches!(r.diff_damage(), FrameDamage::Full));
    }

    #[test]
    fn appended_item_contributes_only_its_own_bounds() {
        let mut r = CpuRasterizer::with_size((100, 100));
        let shared_bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let new_bounds = Rect::new(50.0, 50.0, 4.0, 4.0);
        r.display_list.push(item(1, shared_bounds));
        r.display_list.push(item(2, new_bounds));
        r.history
            .items
            .push((CacheKey::from_hash(1), shared_bounds));

        match r.diff_damage() {
            FrameDamage::Region(rect) => assert_eq!(rect, new_bounds),
            other => panic!("expected Region, got {other:?}"),
        }
    }

    #[test]
    fn static_scene_skips_present_on_repeat_frame() {
        use aurea_raster::paint::Paint;

        let mut r = CpuRasterizer::with_size((32, 32));
        let paint = Paint::new();

        let mut ctx = r.begin_frame().unwrap();
        ctx.clear(Color::rgb(10, 20, 30)).unwrap();
        ctx.draw_rect(Rect::new(2.0, 2.0, 4.0, 4.0), &paint)
            .unwrap();
        drop(ctx);
        assert_eq!(r.end_frame().unwrap(), FrameOutcome::Presented);
        assert!(r.frame_output().is_some());

        let mut ctx = r.begin_frame().unwrap();
        ctx.clear(Color::rgb(10, 20, 30)).unwrap();
        ctx.draw_rect(Rect::new(2.0, 2.0, 4.0, 4.0), &paint)
            .unwrap();
        drop(ctx);

        assert_eq!(r.end_frame().unwrap(), FrameOutcome::Unchanged);
        assert!(r.frame_output().is_some());
    }

    #[test]
    fn each_renderer_publishes_only_its_own_frame() {
        use aurea_raster::paint::Paint;

        let mut first = CpuRasterizer::with_size((16, 16));
        {
            let mut ctx = first.begin_frame().unwrap();
            ctx.clear(Color::rgb(255, 0, 0)).unwrap();
            ctx.draw_rect(Rect::new(1.0, 1.0, 4.0, 4.0), &Paint::new())
                .unwrap();
        }
        first.end_frame().unwrap();

        let mut second = CpuRasterizer::with_size((32, 32));
        {
            let mut ctx = second.begin_frame().unwrap();
            ctx.clear(Color::rgb(0, 0, 255)).unwrap();
            ctx.draw_rect(Rect::new(2.0, 2.0, 8.0, 8.0), &Paint::new())
                .unwrap();
        }
        second.end_frame().unwrap();

        let a = first.frame_output().expect("first drew a frame");
        let b = second.frame_output().expect("second drew a frame");

        assert_eq!((a.width, a.height), (16, 16), "the first renderer's own");
        assert_eq!((b.width, b.height), (32, 32), "and the second's own");
        assert_ne!(
            a.words().as_ptr(),
            b.words().as_ptr(),
            "two buffers, not one shared slot"
        );
    }

    #[test]
    fn an_image_shorter_than_its_size_draws_nothing() {
        let short = Image::new(8, 8, vec![255; 4]);
        let pixels = CpuRasterizer::offscreen((16, 16), 1.0, |ctx| {
            ctx.draw_image(&short, Point::new(0.0, 0.0))?;
            ctx.draw_image_rect(&short, Rect::new(0.5, 0.5, 12.0, 12.0))?;
            let (src, dest) = (
                Rect::new(2.0, 2.0, 4.0, 4.0),
                Rect::new(0.0, 0.0, 16.0, 16.0),
            );
            ctx.draw_image_region(&short, src, dest)?;
            ctx.set_sampling(Sampling::Smooth)?;
            ctx.draw_image_rect(&short, Rect::new(0.0, 0.0, 3.0, 3.0))?;
            ctx.rotate(0.3)?;
            ctx.draw_image(&short, Point::new(4.0, 0.0))
        })
        .expect("a short image is left out, not an error");
        assert!(pixels.rgba.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn a_resized_renderer_has_no_frame_to_publish() {
        let mut r = CpuRasterizer::with_size((16, 16));
        {
            let mut ctx = r.begin_frame().unwrap();
            ctx.clear(Color::rgb(255, 0, 0)).unwrap();
        }
        r.end_frame().unwrap();
        assert!(r.frame_output().is_some());

        r.resize(32, 32).unwrap();

        assert!(
            r.frame_output().is_none(),
            "an empty buffer of the new size is not a frame"
        );
    }

    #[test]
    fn reinitialization_reuses_storage_and_invalidates_old_frame_state() {
        let mut r = CpuRasterizer::with_size((32, 32));
        {
            r.begin_frame()
                .expect("begin")
                .clear(Color::rgb(255, 0, 0))
                .expect("clear");
        }
        r.end_frame().expect("end");
        r.set_damage(Some(Rect::new(4.0, 4.0, 1.0, 1.0)));
        let storage = r.frame_buffer.as_ptr();
        r.init(
            Surface::Cpu,
            SurfaceInfo {
                width: 16,
                height: 16,
                scale_factor: 1.0,
                pixels: None,
            },
        )
        .expect("reinit");
        assert_eq!(r.frame_buffer.as_ptr(), storage);
        assert!(r.frame_output().is_none());
        assert!(r.display_list.items().is_empty());
        assert!(r.pending_damage.is_none());
        assert!(r.pixels().iter().all(|&pixel| pixel == 0));
    }

    #[test]
    fn substantial_window_shrink_releases_oversized_framebuffer_capacity() {
        let mut r = CpuRasterizer::with_size((2048, 1024));
        let large_capacity = r.frame_buffer.capacity();
        r.resize(128, 128).expect("shrink");
        assert_eq!(r.pixels().len(), 128 * 128);
        assert!(r.frame_buffer.capacity() <= 2 * r.pixels().len());
        assert!(large_capacity - r.frame_buffer.capacity() >= (1 << 20));
        let small_storage = r.frame_buffer.as_ptr();
        r.resize(120, 120).expect("small resize");
        assert_eq!(
            r.frame_buffer.as_ptr(),
            small_storage,
            "modest changes retain useful slack"
        );
    }

    #[test]
    fn a_released_frame_frees_its_pixels_and_draws_whole_again() {
        let draw = |r: &mut CpuRasterizer| {
            {
                let mut ctx = r.begin_frame().expect("frame");
                ctx.clear(Color::rgb(10, 20, 30)).expect("clear");
                ctx.draw_rect(
                    Rect::new(4.0, 4.0, 20.0, 10.0),
                    &Paint::new().color(Color::rgb(200, 0, 0)),
                )
                .expect("rect");
            }
            r.end_frame().expect("end");
            r.frame_output().map(|f| f.bytes().to_vec())
        };
        let mut r = CpuRasterizer::with_size((64, 32));
        let first = draw(&mut r).expect("drawn");
        r.release_frame();
        assert_eq!(r.frame_buffer.capacity(), 0, "the pixels are gone");
        assert!(r.frame_output().is_none());
        let again = draw(&mut r).expect("drawn again");
        assert_eq!(first, again, "the same frame, drawn whole");
    }

    #[test]
    fn a_turned_clip_and_gradient_keep_the_turned_outline() {
        // a square turned 45° about its centre is a diamond: its centre is painted, the corners
        // of the square it was are not
        fn render(gradient: bool) -> Vec<u32> {
            let mut r = CpuRasterizer::with_size((64, 64));
            {
                let mut ctx = r.begin_frame().expect("begin");
                ctx.clear(Color::rgb(255, 255, 255)).expect("clear");
                ctx.translate(32.0, 32.0).expect("translate");
                ctx.rotate(FRAC_PI_4).expect("rotate");
                let square = Rect::new(-16.0, -16.0, 32.0, 32.0);
                if gradient {
                    let black = Color::rgb(0, 0, 0);
                    let gradient =
                        LinearGradient::new(Point::new(-16.0, 0.0), Point::new(16.0, 0.0))
                            .stop(0.0, black)
                            .stop(1.0, black);
                    ctx.fill_linear_gradient(&gradient, square)
                        .expect("gradient");
                } else {
                    ctx.clip_rect(square).expect("clip");
                    ctx.draw_rect(
                        Rect::new(-40.0, -40.0, 80.0, 80.0),
                        &Paint::new().color(Color::rgb(0, 0, 0)),
                    )
                    .expect("rect");
                }
            }
            r.end_frame().expect("end");
            r.pixels().to_vec()
        }
        for gradient in [false, true] {
            let px = render(gradient);
            assert_eq!(px[32 * 64 + 32] & 0xFF, 0, "centre, gradient {gradient}");
            assert_eq!(px[18 * 64 + 18] & 0xFF, 255, "corner, gradient {gradient}");
        }
    }

    #[test]
    fn text_turned_a_quarter_runs_down_the_page() {
        let mut r = CpuRasterizer::with_size((64, 160));
        {
            let mut ctx = r.begin_frame().expect("begin");
            ctx.clear(Color::rgb(255, 255, 255)).expect("clear");
            ctx.translate(40.0, 10.0).expect("translate");
            ctx.rotate(FRAC_PI_2).expect("rotate");
            ctx.draw_text("Turned text", Point::new(0.0, 0.0), &Paint::new())
                .expect("text");
        }
        r.end_frame().expect("end");
        let (mut x0, mut x1, mut y0, mut y1) = (u32::MAX, 0, u32::MAX, 0);
        for (i, px) in (0u32..).zip(r.pixels()) {
            if px & 0xFF < 128 {
                let (x, y) = (i % 64, i / 64);
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            }
        }
        assert!(y1 - y0 > 4 * (x1 - x0), "ink {x0}..{x1} x {y0}..{y1}");
        // turned clockwise, the ink above the baseline sits right of it, below the anchor
        assert!(x0 >= 40 && y0 >= 10, "ink {x0}..{x1} x {y0}..{y1}");
    }

    #[test]
    fn trim_memory_keeps_the_frame_and_the_next_frame_draws_as_before() {
        fn render(r: &mut CpuRasterizer, tint: u8) {
            {
                let mut ctx = r.begin_frame().expect("begin");
                ctx.draw_rect(
                    Rect::new(0.0, 0.0, 64.0, 48.0),
                    &Paint::new().color(Color::rgb(tint, 0, 0)),
                )
                .expect("rect");
                let gradient = LinearGradient::new(Point::new(4.0, 0.0), Point::new(60.0, 0.0))
                    .stop(0.0, Color::rgb(0, 0, 0))
                    .stop(1.0, Color::rgb(255, 255, 255));
                ctx.fill_linear_gradient(&gradient, Rect::new(4.0, 4.0, 56.0, 20.0))
                    .expect("gradient");
                let mut outline = Path::new();
                outline
                    .commands
                    .push(PathCommand::MoveTo(Point::new(4.0, 30.0)));
                outline
                    .commands
                    .push(PathCommand::LineTo(Point::new(60.0, 40.0)));
                ctx.draw_path(
                    &outline,
                    &Paint::new().color(Color::rgb(0, 80, 255)).stroke_width(3.0),
                )
                .expect("stroke");
            }
            r.end_frame().expect("end");
        }
        fn rasterizer() -> CpuRasterizer {
            let mut r = CpuRasterizer::with_size((64, 48));
            r.configure(SurfaceInfo::with_size((64, 48), 1.0))
                .expect("configure");
            r
        }

        let mut r = rasterizer();
        render(&mut r, 200);
        let shown = r.pixels().to_vec();
        assert!(!r.scratch.row.ramp.is_empty());
        r.trim_memory();
        assert_eq!(r.pixels(), &shown[..], "the frame buffer is kept");
        assert!(r.scratch.row.ramp.capacity() == 0);
        assert!(r.scratch.dirty.capacity() == 0 && r.scratch.covered.capacity() == 0);

        render(&mut r, 90);
        let mut fresh = rasterizer();
        render(&mut fresh, 90);
        assert_eq!(r.pixels(), fresh.pixels(), "the next frame is unchanged");
    }

    #[cfg(test)]
    mod occlusion {
        use super::*;
        use crate::cpu::damage::mark_occluded;
        use aurea_math::hypot;

        use crate::recording::RecordingContext;
        use crate::renderer::{DrawingContext, Renderer};
        use crate::scene::command::DrawCommand;
        use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem, DisplayList};
        use crate::types::Image;
        use aurea_raster::geometry::point::Point;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::paint::BlendMode;
        use aurea_raster::paint::Paint;
        use aurea_raster::paint::color::Color;

        const W: u32 = TILE_SIZE * 4;
        const H: u32 = TILE_SIZE * 2;
        const TILES_X: u32 = 4;
        const TILES_Y: u32 = 2;

        fn occluder_item(bounds: Rect, blend: BlendMode) -> DisplayItem {
            DisplayItem::new(
                DisplayIndex(0),
                CacheKey::from_hash(1),
                bounds,
                true,
                blend,
                DrawCommand::Clear(Color::rgb(0, 0, 0)),
            )
        }

        fn plain_item(bounds: Rect) -> DisplayItem {
            DisplayItem::new(
                DisplayIndex(0),
                CacheKey::from_hash(2),
                bounds,
                false,
                BlendMode::Normal,
                DrawCommand::Clear(Color::rgb(0, 0, 0)),
            )
        }

        fn occluded(items: &[DisplayItem]) -> Vec<bool> {
            let (mut covered, mut occluded, mut under) = (Vec::new(), Vec::new(), Vec::new());
            mark_occluded(
                items,
                (TILES_X, TILES_Y, W, H),
                &mut covered,
                &mut occluded,
                &mut under,
            );
            occluded
        }

        fn image_item(image: &Image, src: Rect, bounds: Rect) -> DisplayItem {
            let mut list = DisplayList::new();
            let mut ctx = RecordingContext::new(&mut list, W, H);
            ctx.draw_image_region(image, src, bounds).expect("draw");
            drop(ctx);
            list.items()[0].clone()
        }

        #[test]
        fn opaque_images_hide_what_is_under_them() {
            let solid = Image::new(4, 4, vec![255; 64]);
            let mut see_through = vec![255; 64];
            see_through[63] = 254;
            let see_through = Image::new(4, 4, see_through);
            let all = Rect::new(0.0, 0.0, 4.0, 4.0);
            let hides = |image: &Image, src: Rect| {
                occluded(&[plain_item(first_tile()), image_item(image, src, whole())])[0]
            };
            assert!(hides(&solid, all));
            assert!(hides(&solid, Rect::new(1.0, 1.0, 2.0, 2.0)));
            assert!(!hides(&see_through, all));
            assert!(
                !hides(&solid, Rect::new(-1.0, 0.0, 4.0, 4.0)),
                "reaches past the image"
            );
        }

        #[test]
        fn the_last_clear_learns_what_later_draws_cover() {
            let left = Rect::new(0.0, 0.0, TILE_SIZE as f32, H as f32);
            let items = vec![
                plain_item(first_tile()),
                occluder_item(Rect::new(0.0, 0.0, f32::MAX, f32::MAX), BlendMode::Normal),
                occluder_item(left, BlendMode::Normal),
            ];
            let (mut covered, mut occluded, mut under) = (Vec::new(), Vec::new(), Vec::new());
            let dims = (TILES_X, TILES_Y, W, H);
            let last = mark_occluded(&items, dims, &mut covered, &mut occluded, &mut under);
            assert_eq!(last, Some(2), "the covering draw is itself a clear here");
            let mut runs = Vec::new();
            uncovered_runs(
                &[true, false, false, true, false, true, true, false],
                dims,
                |r| {
                    runs.push((r.x, r.y, r.width));
                },
            );
            let t = TILE_SIZE as f32;
            assert_eq!(runs, [(t, 0.0, 2.0 * t), (0.0, t, t), (3.0 * t, t, t)]);
        }

        #[test]
        fn a_clear_under_an_opaque_image_still_shows_around_it() {
            let mut r = CpuRasterizer::with_size((W, H));
            let image = Image::new(1, 1, vec![10, 20, 30, 255]);
            let pixels = frame_of(&mut r, |ctx| {
                ctx.clear(Color::rgb(200, 0, 0)).unwrap();
                ctx.draw_image_rect(&image, Rect::new(0.0, 0.0, (W / 2) as f32, H as f32))
                    .unwrap();
            });
            assert_eq!(pixels[0], 0xff0a_141e);
            assert_eq!(pixels[(W - 1) as usize], 0xffc8_0000);
            assert_eq!(pixels[(W * H - 1) as usize], 0xffc8_0000);
        }

        #[cfg(feature = "effects")]
        #[test]
        fn a_backdrop_reads_what_a_later_opaque_draw_hides() {
            use crate::effect::Effect;
            use aurea_raster::geometry::path::Path;
            let frame = |cover: Color| {
                let mut r = CpuRasterizer::with_size((256, 256));
                frame_of(&mut r, |ctx| {
                    ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                    for x in (0..256).step_by(16) {
                        ctx.draw_rect(
                            Rect::new(x as f32, 0.0, 8.0, 256.0),
                            &Paint::new().color(Color::rgb(255, 255, 255)),
                        )
                        .unwrap();
                    }
                    let left = Path::rounded_rect(Rect::new(0.0, 0.0, 128.0, 128.0), 0.0);
                    ctx.backdrop(&left, &[Effect::Blur(6.0)]).unwrap();
                    let right = Path::rounded_rect(Rect::new(100.0, 0.0, 156.0, 256.0), 0.0);
                    ctx.backdrop(&right, &[Effect::Blur(6.0)]).unwrap();
                    ctx.draw_rect(
                        Rect::new(0.0, 0.0, 128.0, 128.0),
                        &Paint::new().color(cover),
                    )
                    .unwrap();
                })
            };
            let hidden = frame(Color::rgb(0, 0, 0));
            let shown = frame(Color::rgba(0, 0, 0, 254));
            for y in 0..256 {
                for x in 128..256 {
                    let i = y * 256 + x;
                    assert_eq!(hidden[i], shown[i], "at {x},{y}");
                }
            }
        }

        fn whole() -> Rect {
            Rect::new(0.0, 0.0, W as f32, H as f32)
        }
        fn first_tile() -> Rect {
            Rect::new(0.0, 0.0, TILE_SIZE as f32, TILE_SIZE as f32)
        }

        #[test]
        fn a_later_opaque_draw_hides_what_is_under_it() {
            let items = vec![
                plain_item(first_tile()),
                occluder_item(whole(), BlendMode::Normal),
            ];
            assert!(occluded(&items)[0]);
        }

        #[test]
        fn an_earlier_draw_does_not_hide_a_later_one() {
            let items = vec![
                occluder_item(whole(), BlendMode::Normal),
                plain_item(first_tile()),
            ];
            assert!(!occluded(&items)[1]);
        }

        #[test]
        fn a_draw_that_covers_only_part_hides_nothing_outside_it() {
            let last_tile = Rect::new(
                (TILE_SIZE * 3) as f32,
                0.0,
                TILE_SIZE as f32,
                TILE_SIZE as f32,
            );
            let left = Rect::new(0.0, 0.0, TILE_SIZE as f32, H as f32);
            let items = vec![
                plain_item(last_tile),
                occluder_item(left, BlendMode::Normal),
            ];
            assert!(!occluded(&items)[0]);
        }

        #[test]
        fn a_blend_that_is_not_normal_hides_nothing() {
            let items = vec![
                plain_item(first_tile()),
                occluder_item(whole(), BlendMode::Multiply),
            ];
            assert!(!occluded(&items)[0]);
        }

        #[test]
        fn a_draw_that_is_not_opaque_hides_nothing() {
            let items = vec![plain_item(first_tile()), plain_item(whole())];
            assert!(!occluded(&items)[0]);
        }

        #[test]
        fn a_clipped_draw_hides_only_what_its_clip_reaches() {
            let last_tile = Rect::new(
                (TILE_SIZE * 3) as f32,
                0.0,
                TILE_SIZE as f32,
                TILE_SIZE as f32,
            );
            let mut occluder = occluder_item(whole(), BlendMode::Normal);
            occluder.clip = Some(Rect::new(0.0, 0.0, TILE_SIZE as f32, H as f32));
            let items = vec![plain_item(last_tile), occluder];

            assert!(
                !occluded(&items)[0],
                "the draw is clipped to the first tile column and cannot hide the last"
            );
        }

        #[test]
        fn a_clip_that_still_covers_the_item_hides_it() {
            let mut occluder = occluder_item(whole(), BlendMode::Normal);
            occluder.clip = Some(Rect::new(0.0, 0.0, (TILE_SIZE * 2) as f32, H as f32));
            let items = vec![plain_item(first_tile()), occluder];

            assert!(occluded(&items)[0]);
        }

        #[test]
        fn a_circle_covers_less_than_the_square_around_it() {
            let radius = TILE_SIZE as f32;
            let center = Point::new(radius, radius);
            let square = inscribed_square(center, radius);

            assert!(square.width < radius * 2.0, "smaller than the bounds");
            assert!(
                hypot(center.x - square.x, center.y - square.y) <= radius + 0.001,
                "and its corner is still inside the circle"
            );
        }

        #[test]
        fn draws_combine_to_hide_what_neither_covers_alone() {
            let across = Rect::new(0.0, 0.0, (TILE_SIZE * 2) as f32, H as f32);
            let left = Rect::new(0.0, 0.0, TILE_SIZE as f32, H as f32);
            let right = Rect::new(TILE_SIZE as f32, 0.0, TILE_SIZE as f32, H as f32);
            let items = vec![
                plain_item(across),
                occluder_item(left, BlendMode::Normal),
                occluder_item(right, BlendMode::Normal),
            ];

            assert!(occluded(&items)[0]);
        }

        #[test]
        fn a_draw_ending_inside_a_tile_does_not_claim_it() {
            let half = Rect::new(0.0, 0.0, (TILE_SIZE / 2) as f32, H as f32);
            let items = vec![
                plain_item(first_tile()),
                occluder_item(half, BlendMode::Normal),
            ];

            assert!(!occluded(&items)[0], "half a tile is not a covered tile");
        }

        fn frame_of(
            r: &mut CpuRasterizer,
            scene: impl FnOnce(&mut dyn DrawingContext),
        ) -> Vec<u32> {
            let mut ctx = r.begin_frame().unwrap();
            scene(&mut *ctx);
            drop(ctx);
            r.end_frame().unwrap();
            r.frame_buffer.clone()
        }

        #[test]
        fn repeated_frames_of_the_same_scene_are_stable() {
            let mut r = CpuRasterizer::with_size((240, 160));
            let scene = |caret_x: f32| {
                move |ctx: &mut dyn DrawingContext| {
                    ctx.clear(Color::rgb(16, 18, 22)).unwrap();
                    let panel = Paint::new().color(Color::rgb(30, 34, 40));
                    ctx.draw_rect(Rect::new(0.0, 0.0, 240.0, 40.0), &panel)
                        .unwrap();
                    let text = Paint::new().color(Color::rgb(200, 200, 210));
                    for row in 0..6u8 {
                        let y = 50.0 + f32::from(row) * 14.0;
                        ctx.draw_rect(Rect::new(8.0, y, 180.0, 8.0), &text).unwrap();
                    }
                    let caret = Paint::new().color(Color::rgb(255, 220, 120));
                    ctx.draw_rect(Rect::new(caret_x, 50.0, 2.0, 84.0), &caret)
                        .unwrap();
                }
            };
            frame_of(&mut r, scene(20.0));
            let settled = frame_of(&mut r, scene(20.0));
            assert_eq!(
                settled,
                frame_of(&mut r, scene(20.0)),
                "an unchanged scene changed"
            );
            frame_of(&mut r, scene(60.0));
            assert_eq!(
                settled,
                frame_of(&mut r, scene(20.0)),
                "the caret left a mark"
            );
        }

        #[test]
        fn content_returns_when_an_overlay_is_dismissed() {
            let mut r = CpuRasterizer::with_size((240, 160));
            let scene = |overlay: bool| {
                move |ctx: &mut dyn DrawingContext| {
                    ctx.clear(Color::rgb(16, 18, 22)).unwrap();
                    let text = Paint::new().color(Color::rgb(200, 200, 210));
                    for row in 0..8u8 {
                        let y = 20.0 + f32::from(row) * 14.0;
                        ctx.draw_rect(Rect::new(8.0, y, 200.0, 8.0), &text).unwrap();
                    }
                    if overlay {
                        let panel = Paint::new().color(Color::rgb(40, 44, 52));
                        ctx.draw_rect(Rect::new(0.0, 0.0, 240.0, 160.0), &panel)
                            .unwrap();
                    }
                }
            };
            frame_of(&mut r, scene(false));
            let without = frame_of(&mut r, scene(false));
            frame_of(&mut r, scene(true));
            assert_eq!(
                without,
                frame_of(&mut r, scene(false)),
                "covered content did not return"
            );
        }
    }

    #[cfg(test)]
    mod tile {
        use super::*;
        use crate::cpu::tiles::tile_range;
        use crate::renderer::Renderer;
        use crate::scene::command::DrawCommand;
        use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem};
        use crate::types::Image;
        use aurea_raster::geometry::path::Path;
        use aurea_raster::geometry::point::Point;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::paint::BlendMode;
        use aurea_raster::paint::Paint;
        use aurea_raster::paint::PaintStyle;
        use aurea_raster::paint::color::Color;
        use aurea_raster::raster::pixel;

        fn tile() -> f32 {
            TILE_SIZE as f32
        }

        fn two_by_two() -> CpuRasterizer {
            CpuRasterizer::with_size((TILE_SIZE * 2, TILE_SIZE * 2))
        }

        fn whole() -> Rect {
            Rect::new(0.0, 0.0, tile() * 2.0, tile() * 2.0)
        }

        fn inside(tx: f32, ty: f32) -> Rect {
            Rect::new(tx * tile() + 4.0, ty * tile() + 4.0, 8.0, 8.0)
        }

        fn item(key: u64, bounds: Rect) -> DisplayItem {
            DisplayItem::new(
                DisplayIndex(0),
                CacheKey::from_hash(key),
                bounds,
                false,
                BlendMode::Normal,
                DrawCommand::Clear(Color::rgb(0, 0, 0)),
            )
        }

        #[test]
        fn tile_range_clamps_huge_bounds_to_grid() {
            let max = Rect::new(0.0, 0.0, f32::MAX, f32::MAX);
            assert_eq!(tile_range(max, 3, 2), (0, 0, 3, 2));
        }

        #[test]
        fn changing_one_tiles_item_leaves_other_tile_clean() {
            let mut r = two_by_two();
            let a = inside(0.0, 0.0);
            let b = inside(1.0, 1.0);
            let full = whole();

            r.display_list.push(item(1, a));
            r.display_list.push(item(2, b));
            let dirty = r.compute_dirty_tiles(Some(full), None, 2, 2);
            assert!(dirty[0], "tile (0,0) dirty on first computation");
            assert!(dirty[3], "tile (1,1) dirty on first computation");

            r.display_list.clear();
            r.display_list.push(item(10, a));
            r.display_list.push(item(2, b));
            let dirty = r.compute_dirty_tiles(Some(full), None, 2, 2);
            assert!(dirty[0], "tile (0,0) dirty: its item's cache key changed");
            assert!(!dirty[1], "tile (1,0) is empty and unchanged");
            assert!(!dirty[2], "tile (0,1) is empty and unchanged");
            assert!(!dirty[3], "tile (1,1) clean: its item is unchanged");
        }

        #[test]
        fn forced_damage_marks_tile_dirty_regardless_of_hash() {
            let mut r = two_by_two();
            let a = inside(0.0, 0.0);
            let forced = inside(1.0, 1.0);
            let full = whole();

            r.display_list.push(item(1, a));
            let _ = r.compute_dirty_tiles(Some(full), None, 2, 2);

            let dirty = r.compute_dirty_tiles(Some(full), Some(forced), 2, 2);
            assert!(!dirty[0], "tile (0,0) unchanged and not forced");
            assert!(dirty[3], "tile (1,1) forced dirty by set_damage");
        }

        #[test]
        fn a_spanning_item_does_not_drag_in_its_clean_tiles() {
            let mut r = two_by_two();
            let full = whole();
            let spanning = Rect::new(tile() - 16.0, 4.0, 40.0, 8.0);
            let small = inside(0.0, 0.0);

            r.display_list.push(item(100, spanning));
            r.display_list.push(item(1, small));
            let _ = r.compute_dirty_tiles(Some(full), None, 2, 2);

            r.display_list.clear();
            r.display_list.push(item(100, spanning));
            r.display_list.push(item(2, small));
            let dirty = r.compute_dirty_tiles(Some(full), None, 2, 2);

            assert!(dirty[0], "tile (0,0) dirty: small's cache key changed");
            assert!(
                !dirty[1],
                "tile (1,0) stays clean: the spanning item is clipped to the repaint"
            );
            assert!(!dirty[2], "tile (0,1) untouched");
            assert!(!dirty[3], "tile (1,1) untouched");
        }

        #[test]
        fn a_clean_tile_inside_the_repaint_keeps_its_items() {
            let mut r = CpuRasterizer::with_size((512, 512));
            let background = Paint::new().color(Color::rgb(1, 2, 3));
            let kept = Paint::new().color(Color::rgb(200, 100, 50));
            let frame = |r: &mut CpuRasterizer, corner: Color| {
                let corner = Paint::new().color(corner);
                let mut ctx = r.begin_frame().unwrap();
                ctx.draw_rect(Rect::new(0.0, 0.0, 512.0, 512.0), &background)
                    .unwrap();
                ctx.draw_rect(Rect::new(4.0, 4.0, 8.0, 8.0), &corner)
                    .unwrap();
                ctx.draw_rect(Rect::new(300.0, 4.0, 8.0, 8.0), &kept)
                    .unwrap();
                ctx.draw_rect(Rect::new(300.0, 300.0, 8.0, 8.0), &corner)
                    .unwrap();
                drop(ctx);
                r.end_frame().unwrap();
            };
            frame(&mut r, Color::rgb(10, 20, 30));
            frame(&mut r, Color::rgb(0, 255, 0));

            let bw = r.width;
            assert_eq!(
                pixel::pixel_at(&r.frame_buffer, bw, 8, 8),
                pixel::color_to_u32(Color::rgb(0, 255, 0))
            );
            assert_eq!(
                pixel::pixel_at(&r.frame_buffer, bw, 304, 8),
                pixel::color_to_u32(kept.color)
            );
        }

        #[test]
        fn an_image_blit_adds_nothing_of_its_own() {
            let size = 170u32;
            let last = size - 1;
            let mut data = Vec::with_capacity((size * size * 4) as usize);
            for y in 0..size {
                for x in 0..size {
                    let v = u8::try_from(255 - y * 255 / last).expect("fits");
                    let s = u8::try_from(x * 255 / last).expect("fits");
                    let min =
                        u8::try_from(u32::from(v) * (255 - u32::from(s)) / 255).expect("fits");
                    data.extend_from_slice(&[v, min, min, 255]);
                }
            }
            let image = Image::new(size, size, data);
            let dest = Rect::new(33.4, 57.6, 170.0, 170.0);
            let card = Paint::new().color(Color::rgb(40, 44, 52));

            let mut r = CpuRasterizer::with_size((512, 512));
            for _ in 0..2 {
                let mut ctx = r.begin_frame().unwrap();
                ctx.draw_rect(Rect::new(0.0, 0.0, 512.0, 512.0), &card)
                    .unwrap();
                ctx.draw_image_rect(&image, dest).unwrap();
                drop(ctx);
                r.end_frame().unwrap();
            }

            let bw = r.width;
            for y in 131..169u32 {
                for x in 1..40u32 {
                    let px = pixel::pixel_at(&r.frame_buffer, bw, 34 + x, 58 + y);
                    let brightest = [(px >> 16) & 0xFF, (px >> 8) & 0xFF, px & 0xFF]
                        .into_iter()
                        .max()
                        .unwrap_or(0);
                    assert!(brightest < 60, "pixel ({x}, {y}) of the image is {px:08x}");
                }
            }
        }

        /// Draws `shape` at each place, repainting only what changed, and compares every frame with
        /// the same frame drawn fresh: a shape reaching past its bounds leaves pixels behind.
        fn moves_clean(
            name: &str,
            shape: impl Fn(&mut dyn DrawingContext, f32, f32) -> AureaResult<()>,
        ) {
            let frame = |r: &mut CpuRasterizer, x: f32, y: f32| {
                let mut ctx = r.begin_frame().expect("frame");
                ctx.clear(Color::rgb(10, 10, 14)).expect("clear");
                shape(&mut *ctx, x, y).expect("shape");
                drop(ctx);
                r.end_frame().expect("end");
            };
            let mut moving = CpuRasterizer::with_size((320, 240));
            // Sub-pixel steps, so edges land at many offsets from the pixel and tile grids.
            for step in 0..600_u16 {
                let x = 8.0 + f32::from(step) * 0.3125;
                let y = 6.0 + f32::from(step) * 0.28125;
                frame(&mut moving, x, y);
                let mut fresh = CpuRasterizer::with_size((320, 240));
                frame(&mut fresh, x, y);
                assert!(
                    moving.pixels() == fresh.pixels(),
                    "{name} leaves pixels at step {step}"
                );
            }
        }

        #[test]
        fn a_moving_shape_leaves_nothing_behind() {
            let fill = Paint::new().color(Color::rgb(240, 200, 80));
            let line = Paint::new()
                .color(Color::rgb(240, 200, 80))
                .style(PaintStyle::Stroke)
                .stroke_width(1.5);
            moves_clean("a filled circle", |c, x, y| {
                c.draw_circle(Point::new(x, y), 15.0, &fill)
            });
            moves_clean("a stroked circle", |c, x, y| {
                c.draw_circle(Point::new(x, y), 15.0, &line)
            });
            moves_clean("a filled round rect", |c, x, y| {
                c.draw_round_rect(Rect::new(x, y, 30.0, 20.0), 6.0, &fill)
            });
            moves_clean("a stroked round rect", |c, x, y| {
                c.draw_round_rect(Rect::new(x, y, 30.0, 20.0), 6.0, &line)
            });
            moves_clean("a filled rect", |c, x, y| {
                c.draw_rect(Rect::new(x, y, 30.0, 20.0), &fill)
            });
            moves_clean("a stroked rect", |c, x, y| {
                c.draw_rect(Rect::new(x, y, 30.0, 20.0), &line)
            });
            moves_clean("a stroked path", |c, x, y| {
                c.draw_path(&Path::rounded_rect(Rect::new(x, y, 30.0, 20.0), 6.0), &line)
            });
            moves_clean("a shadow", |c, x, y| {
                c.draw_shadow(
                    Rect::new(x, y, 30.0, 20.0),
                    6.0,
                    4.0,
                    Color::rgba(0, 0, 0, 160),
                )
            });
        }
    }

    #[cfg(test)]
    mod scale {
        use super::*;
        use crate::geometry::Transform;
        use crate::renderer::{DrawingContext, Renderer};
        use crate::surface::{Surface, SurfaceInfo};
        use crate::types::{Image, Sampling};
        use aurea_math::{floor, round};
        use aurea_raster::geometry::path::{Path, PathCommand};
        use aurea_raster::geometry::point::Point;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::numeric::f32_to_u32_clamped;
        use aurea_raster::paint::Paint;
        use aurea_raster::paint::PaintStyle;
        use aurea_raster::paint::color::Color;
        use aurea_raster::raster::pixel;
        use core::f32::consts::TAU;

        fn frame_at(scale: f32, draw: impl FnOnce(&mut dyn DrawingContext)) -> CpuRasterizer {
            let mut r = CpuRasterizer::with_size((40, 40));
            r.init(
                Surface::Cpu,
                SurfaceInfo {
                    width: 40,
                    height: 40,
                    scale_factor: scale,
                    pixels: None,
                },
            )
            .unwrap();
            let mut ctx = r.begin_frame().unwrap();
            draw(&mut *ctx);
            drop(ctx);
            r.end_frame().unwrap();
            r
        }

        #[test]
        fn logical_rects_land_on_their_physical_pixels() {
            let red = Color::rgb(255, 0, 0);
            for scale in [1.25f32, 1.5, 2.0] {
                let r = frame_at(scale, |ctx| {
                    ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                    ctx.draw_rect(Rect::new(10.0, 10.0, 20.0, 20.0), &Paint::new().color(red))
                        .unwrap();
                });
                let (_, _, w, h) = r.get_buffer();
                let side = f32_to_u32_clamped(round(40.0 * scale));
                assert_eq!((w, h), (side, side), "buffer at {scale}");
                let at = |logical: f32| f32_to_u32_clamped(floor(logical * scale));
                let buf = r.pixels();
                assert_eq!(
                    pixel::pixel_at(buf, w, at(10.5), at(10.5)),
                    pixel::color_to_u32(red),
                    "inside at {scale}"
                );
                assert_eq!(
                    pixel::pixel_at(buf, w, at(29.5), at(29.5)),
                    pixel::color_to_u32(red),
                    "far corner at {scale}"
                );
                assert_ne!(
                    pixel::pixel_at(buf, w, at(9.0), at(9.0)),
                    pixel::color_to_u32(red),
                    "outside at {scale}"
                );
                assert_ne!(
                    pixel::pixel_at(buf, w, at(31.0), at(31.0)),
                    pixel::color_to_u32(red),
                    "past it at {scale}"
                );
            }
        }

        #[test]
        fn a_stroke_scales_its_width_with_the_display() {
            for scale in [1.25f32, 1.5, 2.0] {
                let r = frame_at(scale, |ctx| {
                    ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                    let paint = Paint::new()
                        .color(Color::rgb(255, 255, 255))
                        .style(PaintStyle::Stroke)
                        .stroke_width(4.0);
                    ctx.draw_line(0.0, 20.0, 40.0, 20.0, &paint).unwrap();
                });
                let (_, _, w, h) = r.get_buffer();
                let column: Vec<u32> = (0..h)
                    .map(|y| pixel::pixel_at(r.pixels(), w, w / 2, y))
                    .collect();
                let lit = column.iter().filter(|&&p| p & 0xFF > 0x80).count();
                let want = 4.0 * scale;
                #[allow(clippy::cast_precision_loss)]
                let got = lit as f32;
                assert!(
                    (got - want).abs() <= 1.0,
                    "a 4px line is {want} device pixels at {scale}, got {got}"
                );
            }
        }

        #[test]
        fn snapped_borders_have_no_soft_edges() {
            let white = Color::rgb(255, 255, 255);
            for scale in [1.25f32, 1.5, 1.75] {
                for snap in [false, true] {
                    let r = frame_at(scale, |ctx| {
                        ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                        ctx.set_pixel_snap(snap).unwrap();
                        let line = Paint::new()
                            .color(white)
                            .style(PaintStyle::Stroke)
                            .stroke_width(1.0);
                        ctx.draw_line(0.0, 10.3, 40.0, 10.3, &line).unwrap();
                        ctx.draw_rect(Rect::new(5.2, 15.1, 20.0, 12.0), &line)
                            .unwrap();
                        let hair = Paint::new().color(white);
                        ctx.draw_rect(Rect::new(0.0, 33.3, 40.0, 0.4), &hair)
                            .unwrap();
                    });
                    let (_, _, w, h) = r.get_buffer();
                    let column: Vec<u32> = (0..h)
                        .map(|y| {
                            pixel::pixel_at(r.pixels(), w, f32_to_u32_clamped(2.5 * scale), y)
                                & 0xFF
                        })
                        .collect();
                    let soft = column.iter().filter(|&&v| v > 8 && v < 247).count();
                    let lit = column.iter().filter(|&&v| v >= 247).count();
                    if snap {
                        let rule = f32_to_u32_clamped(round(scale)) as usize;
                        assert_eq!(soft, 0, "soft rows at {scale}: {column:?}");
                        assert_eq!(
                            lit,
                            rule + 1,
                            "the rule and the hairline at {scale}: {column:?}"
                        );
                    }
                    if snap {
                        let border = f32_to_u32_clamped(round(scale)) as usize;
                        let row = f32_to_u32_clamped(20.0 * scale);
                        let line: Vec<u32> = (0..w)
                            .map(|x| pixel::pixel_at(r.pixels(), w, x, row) & 0xFF)
                            .collect();
                        let soft = line.iter().filter(|&&v| v > 8 && v < 247).count();
                        assert_eq!(soft, 0, "{line:?}");
                        let lit = line.iter().filter(|&&v| v >= 247).count();
                        assert_eq!(lit, 2 * border, "{line:?}");
                    }
                }
            }
        }

        #[test]
        fn image_dest_rects_land_on_their_physical_pixels() {
            let green = Color::rgb(0, 255, 0);
            let image = Image::new(4, 4, [0, 255, 0, 255].repeat(16));
            for scale in [1.25f32, 1.5, 2.0] {
                for zoomed in [false, true] {
                    let r = frame_at(scale, |ctx| {
                        ctx.clear(Color::rgb(0, 0, 0)).unwrap();
                        ctx.set_sampling(Sampling::Nearest).unwrap();
                        if zoomed {
                            ctx.save().unwrap();
                            ctx.transform(
                                Transform::scale(5.0, 5.0)
                                    .multiply(Transform::translate(10.0, 10.0)),
                            )
                            .unwrap();
                            ctx.draw_image_rect(&image, Rect::new(0.0, 0.0, 4.0, 4.0))
                                .unwrap();
                            ctx.restore().unwrap();
                        } else {
                            ctx.draw_image_rect(&image, Rect::new(10.0, 10.0, 20.0, 20.0))
                                .unwrap();
                        }
                    });
                    let (_, _, w, _) = r.get_buffer();
                    let at = |logical: f32| f32_to_u32_clamped(floor(logical * scale));
                    let px = |x: f32, y: f32| pixel::pixel_at(r.pixels(), w, at(x), at(y));
                    let case = format!("at {scale}, zoomed {zoomed}");
                    assert_eq!(px(10.5, 10.5), pixel::color_to_u32(green), "inside {case}");
                    assert_eq!(
                        px(29.5, 29.5),
                        pixel::color_to_u32(green),
                        "far corner {case}"
                    );
                    assert_ne!(px(9.0, 9.0), pixel::color_to_u32(green), "outside {case}");
                    assert_ne!(px(31.0, 31.0), pixel::color_to_u32(green), "past it {case}");
                }
            }
        }

        /// One white shape on black, `size` device pixels square, snapping on.
        fn shape_frame(
            scale: f32,
            size: u32,
            draw: impl FnOnce(&mut dyn DrawingContext),
        ) -> Vec<u8> {
            let mut r = CpuRasterizer::with_size((size, size));
            r.set_blend_space(BlendSpace::Srgb);
            r.init(
                Surface::Cpu,
                SurfaceInfo {
                    width: size,
                    height: size,
                    scale_factor: scale,
                    pixels: None,
                },
            )
            .unwrap();
            let mut ctx = r.begin_frame().unwrap();
            ctx.clear(Color::rgb(0, 0, 0)).unwrap();
            ctx.set_pixel_snap(true).unwrap();
            draw(&mut *ctx);
            drop(ctx);
            r.end_frame().unwrap();
            let (_, _, w, _) = r.get_buffer();
            (0..size)
                .flat_map(|y| (0..size).map(move |x| (x, y)))
                .map(|(x, y)| (pixel::pixel_at(r.pixels(), w, x, y) & 0xFF) as u8)
                .collect()
        }

        /// Per-pixel coverage of the ring `inner..=outer` round `center`, from a 16 by 16 grid.
        fn ring_truth(px: u32, py: u32, center: (f32, f32), inner: f32, outer: f32) -> f32 {
            let mut inside = 0.0;
            for sy in 0..16 {
                for sx in 0..16 {
                    let dx = px as f32 + (sx as f32 + 0.5) / 16.0 - center.0;
                    let dy = py as f32 + (sy as f32 + 0.5) / 16.0 - center.1;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d >= inner && d <= outer {
                        inside += 255.0 / 256.0;
                    }
                }
            }
            inside
        }

        // `draw_circle` and the same circle as a path are both near the true coverage, so they
        // agree with each other.
        /// Worst error of `draw_circle`, of the circle as a path, and between them, for circle `i`.
        fn circle_errors(scale: f32, stroked: bool, i: u32) -> [f32; 3] {
            const SIZE: u32 = 80;
            let frac = |k: u32| ((i * k) % 100) as f32 / 100.0;
            // A ring's edge needs a radius of a few pixels to read as straight.
            let radius = if stroked { 4.0 } else { 2.0 } + frac(13) * 14.0;
            let center = Point::new(18.0 + frac(37), 17.0 + frac(53));
            let width = 0.5 + frac(29) * 3.0;
            let paint = Paint::new().color(Color::rgb(255, 255, 255));
            let paint = if stroked {
                paint.style(PaintStyle::Stroke).stroke_width(width)
            } else {
                paint
            };
            let circle = shape_frame(scale, SIZE, |ctx| {
                ctx.draw_circle(center, radius, &paint).unwrap();
            });
            let path = shape_frame(scale, SIZE, |ctx| {
                let mut p = Path::new();
                p.arc(center, radius, (0.0, TAU), false);
                p.commands.push(PathCommand::Close);
                ctx.draw_path(&p, &paint).unwrap();
            });
            let (inner, outer) = if stroked {
                (radius - width / 2.0, radius + width / 2.0)
            } else {
                (0.0, radius)
            };
            let mid = (center.x * scale, center.y * scale);
            let mut worst = [0.0f32; 3];
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let at = (y * SIZE + x) as usize;
                    let truth = ring_truth(x, y, mid, inner * scale, outer * scale);
                    worst[0] = worst[0].max((f32::from(circle[at]) - truth).abs());
                    worst[1] = worst[1].max((f32::from(path[at]) - truth).abs());
                    worst[2] = worst[2].max(circle[at].abs_diff(path[at]).into());
                }
            }
            worst
        }

        #[test]
        fn circles_and_circle_paths_agree_with_true_coverage() {
            for scale in [1.0f32, 1.5, 2.0] {
                for stroked in [false, true] {
                    let mut worst = [0.0f32; 3];
                    for i in 0..60 {
                        let each = circle_errors(scale, stroked, i);
                        worst = [0, 1, 2].map(|k| worst[k].max(each[k]));
                    }
                    let [worst_circle, worst_path, worst_between] = worst;
                    let case = format!("scale {scale}, stroked {stroked}");
                    assert!(worst_circle <= 12.0, "circle off by {worst_circle}, {case}");
                    assert!(worst_path <= 16.0, "path off by {worst_path}, {case}");
                    assert!(
                        worst_between <= 16.0,
                        "they differ by {worst_between}, {case}"
                    );
                }
            }
        }

        // A snapped stroke covers whole device pixels: its outer edges round like a fill's, and
        // it is `round(width)` pixels thick inward from them.
        #[test]
        fn snapped_rect_strokes_cover_whole_pixels_on_the_fill_grid() {
            const SIZE: u32 = 48;
            for scale in [1.0f32, 1.5, 2.0] {
                for width in [1.0f32, 2.0] {
                    for i in 0..400u32 {
                        let frac = |k: u32| ((i * k) % 200) as f32 / 100.0;
                        let (x, y) = (2.0 + frac(37), 2.0 + frac(53));
                        let (w, h) = (6.0 + frac(71) * 3.0, 5.0 + frac(29) * 4.0);
                        let rect = Rect::new(x, y, w, h);
                        let px = shape_frame(scale, SIZE, |ctx| {
                            let paint = Paint::new()
                                .color(Color::rgb(255, 255, 255))
                                .style(PaintStyle::Stroke)
                                .stroke_width(width);
                            ctx.draw_rect(rect, &paint).unwrap();
                        });
                        let t = round(width * scale).max(1.0);
                        let edge = |start: f32, len: f32| {
                            let a = round(start * scale - t / 2.0);
                            let b = round((start + len) * scale + t / 2.0);
                            (a, b.max(a + t + 1.0))
                        };
                        let (xa, xb) = edge(x, w);
                        let (ya, yb) = edge(y, h);
                        for py in 0..SIZE {
                            for pxl in 0..SIZE {
                                let (fx, fy) = (pxl as f32, py as f32);
                                let inside = fx >= xa && fx < xb && fy >= ya && fy < yb;
                                let hollow =
                                    fx >= xa + t && fx < xb - t && fy >= ya + t && fy < yb - t;
                                let want = if inside && !hollow { 255 } else { 0 };
                                let got = px[(py * SIZE + pxl) as usize];
                                assert!(
                                    got == want,
                                    "scale {scale} width {width} rect {rect:?} at ({pxl},{py}): want {want}, got {got}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(test)]
    mod frames {
        use super::*;
        use crate::renderer::Renderer;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::paint::Paint;

        #[cfg(feature = "std")] // times read zero without a clock
        #[test]
        fn counted_frame_reports_hidden_rect_and_rect_time() {
            use crate::cpu::CommandKind;
            use crate::renderer::FrameOutcome;
            use core::time::Duration;

            let mut r = CpuRasterizer::with_size((256, 256));
            r.set_counting(true);
            let paint = Paint::new();
            let mut ctx = r.begin_frame().unwrap();
            ctx.draw_rect(Rect::new(0.0, 0.0, 100.0, 100.0), &paint)
                .unwrap();
            ctx.draw_rect(Rect::new(0.0, 0.0, 200.0, 200.0), &paint)
                .unwrap();
            ctx.draw_rect(Rect::new(128.0, 128.0, 100.0, 100.0), &paint)
                .unwrap();
            drop(ctx);

            assert_eq!(r.end_frame().unwrap(), FrameOutcome::Presented);
            let c = *r.frame_counters().expect("counters");
            assert_eq!((c.items, c.drawn, c.hidden, c.skipped_clean), (3, 2, 1, 0));
            let rects = c.kinds[CommandKind::Rect as usize];
            assert_eq!(rects.count, 2);
            assert!(rects.time > Duration::ZERO);
            assert!(c.total > Duration::ZERO);
        }
    }

    #[cfg(test)]
    mod band {
        use super::*;
        use aurea_raster::clip::ClipBox;

        use crate::renderer::{DrawingContext, Renderer};
        use crate::surface::{Surface, SurfaceInfo};
        use crate::types::{Image, Sampling};
        use aurea_foundation::AureaResult;
        use aurea_raster::geometry::path::FillRule;
        use aurea_raster::geometry::path::Path;
        use aurea_raster::geometry::path::PathCommand;
        use aurea_raster::geometry::point::Point;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::paint::BlendMode;
        use aurea_raster::paint::Paint;
        use aurea_raster::paint::PaintStyle;
        use aurea_raster::paint::color::Color;
        use aurea_raster::paint::gradient::GradientStop;
        use aurea_raster::paint::gradient::LinearGradient;
        use aurea_raster::paint::gradient::RadialGradient;

        fn path(points: &[(f32, f32)], rule: FillRule) -> Path {
            let mut path = Path::new();
            path.fill_rule = rule;
            for (i, &(x, y)) in points.iter().enumerate() {
                let p = Point::new(x, y);
                path.commands.push(if i == 0 {
                    PathCommand::MoveTo(p)
                } else {
                    PathCommand::LineTo(p)
                });
            }
            path.commands.push(PathCommand::Close);
            path
        }

        /// One of every kind of draw, over row edges a band may split.
        fn scene(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            let stops = [
                GradientStop::new(0.0, Color::rgba(255, 0, 0, 255)),
                GradientStop::new(1.0, Color::rgba(0, 0, 255, 120)),
            ];
            let mut pixels = Vec::new();
            for y in 0..16u8 {
                for x in 0..16u8 {
                    let a = if (x + y) % 3 == 0 { 120 } else { 255 };
                    pixels.extend_from_slice(&[x * 16, y * 16, 90, a]);
                }
            }
            let image = Image::new(16, 16, pixels);
            ctx.clear(Color::rgb(20, 24, 30))?;
            ctx.draw_rect(
                Rect::new(3.3, 2.7, 150.4, 40.6),
                &Paint::new().color(Color::rgba(200, 120, 40, 180)),
            )?;
            ctx.draw_round_rect(
                Rect::new(20.5, 30.25, 90.0, 70.0),
                14.0,
                &Paint::new().color(Color::rgb(40, 160, 90)),
            )?;
            ctx.draw_shadow(
                Rect::new(110.0, 20.0, 60.0, 50.0),
                8.0,
                12.0,
                Color::rgba(0, 0, 0, 160),
            )?;
            ctx.draw_circle(
                Point::new(60.0, 120.0),
                33.3,
                &Paint::new().color(Color::rgba(250, 250, 0, 200)),
            )?;
            let ring = Paint::new()
                .color(Color::rgb(255, 255, 255))
                .style(PaintStyle::Stroke)
                .stroke_width(3.5);
            ctx.draw_circle(Point::new(140.0, 130.0), 28.0, &ring)?;
            let star = path(
                &[
                    (100.0, 60.0),
                    (130.0, 150.0),
                    (60.0, 95.0),
                    (140.0, 95.0),
                    (70.0, 150.0),
                ],
                FillRule::EvenOdd,
            );
            ctx.draw_path(&star, &Paint::new().color(Color::rgba(90, 200, 255, 210)))?;
            let dashed = Paint::new()
                .color(Color::rgb(255, 80, 80))
                .style(PaintStyle::Stroke)
                .stroke_width(2.5)
                .dash(&[6.0, 4.0], 1.5);
            ctx.draw_path(&star, &dashed)?;
            ctx.fill_linear_gradient(
                &LinearGradient::new(Point::new(0.0, 150.0), Point::new(180.0, 190.0))
                    .with_stops(&stops),
                Rect::new(0.0, 150.0, 180.0, 40.0),
            )?;
            ctx.fill_radial_gradient(
                &RadialGradient::new(Point::new(160.0, 60.0), 40.0).with_stops(&stops),
                Rect::new(120.0, 20.0, 80.0, 80.0),
            )?;
            ctx.draw_image_rect(&image, Rect::new(5.0, 60.0, 50.0, 70.0))?;
            ctx.set_sampling(Sampling::Smooth)?;
            ctx.draw_image_rect(&image, Rect::new(150.0, 150.0, 9.0, 11.0))?;
            ctx.set_sampling(Sampling::Nearest)?;
            ctx.draw_image_region(
                &image,
                Rect::new(2.0, 2.0, 8.0, 8.0),
                Rect::new(170.0, 100.0, 27.0, 33.0),
            )?;
            ctx.draw_text(
                "Bands 한글 ok",
                Point::new(12.0, 60.0),
                &Paint::new().color(Color::rgb(240, 240, 240)),
            )?;
            ctx.save()?;
            ctx.clip_path(&path(
                &[(10.3, 10.7), (190.6, 30.1), (150.2, 190.9), (20.4, 170.35)],
                FillRule::NonZero,
            ))?;
            ctx.set_alpha(0.6)?;
            ctx.set_blend_mode(BlendMode::Multiply)?;
            ctx.draw_rect(
                Rect::new(0.0, 80.0, 200.0, 37.0),
                &Paint::new().color(Color::rgb(30, 220, 200)),
            )?;
            ctx.restore()?;
            ctx.save()?;
            ctx.clip_rect(Rect::new(40.5, 40.5, 50.0, 113.0))?;
            ctx.rotate(0.3)?;
            ctx.draw_rect(
                Rect::new(40.0, 20.0, 90.0, 20.0),
                &Paint::new().color(Color::rgb(255, 0, 255)),
            )?;
            ctx.draw_image_rect(&image, Rect::new(60.0, 40.0, 40.0, 40.0))?;
            ctx.restore()
        }

        fn drawn(threads: usize, band_min: usize, (scale, side): (f32, u32)) -> Vec<u32> {
            let (w, h) = (side, side);
            let mut r = CpuRasterizer::with_size((w, h));
            r.init(
                Surface::Cpu,
                SurfaceInfo {
                    width: w,
                    height: h,
                    scale_factor: scale,
                    pixels: None,
                },
            )
            .expect("init");
            r.set_threads(Some(threads));
            r.band_min = band_min;
            let mut ctx = r.begin_frame().expect("frame");
            scene(&mut *ctx).expect("scene");
            drop(ctx);
            r.end_frame().expect("end");
            r.frame_buffer.clone()
        }

        #[test]
        fn bands_draw_the_same_pixels_as_one_thread() {
            for scale in [(1.0, 200), (1.5, 300), (2.0, 400)] {
                let one = drawn(1, 1, scale);
                for threads in [2, 3, 7] {
                    let banded = drawn(threads, 1, scale);
                    let differ = one.iter().zip(&banded).filter(|(a, b)| a != b).count();
                    assert_eq!(differ, 0, "{threads} bands at {}x", scale.0);
                }
            }
        }

        #[test]
        fn small_damage_stays_on_one_thread() {
            let mut r = CpuRasterizer::with_size((100, 100));
            r.set_threads(Some(8));
            let small = ClipBox::surface(100, 100);
            assert_eq!(r.band_count(small), 1, "10k pixels");
            r.band_min = 1;
            assert_eq!(r.band_count(small), 8);
            r.set_counting(true);
            assert_eq!(r.band_count(small), 1, "counters time items on one thread");
        }
    }

    #[cfg(test)]
    mod offscreen {
        use super::*;

        use crate::renderer::DrawingContext;
        use aurea_foundation::AureaResult;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::paint::Paint;
        use aurea_raster::paint::color::Color;

        fn half_white(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(0, 0, 0))?;
            let half = Paint::new().color(Color::rgba(255, 255, 255, 128));
            ctx.draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &half)
        }

        fn red_after(space: Option<BlendSpace>) -> i32 {
            let image = match space {
                Some(s) => CpuRasterizer::offscreen_in(s, (4, 4), 1.0, half_white),
                None => CpuRasterizer::offscreen((4, 4), 1.0, half_white),
            }
            .expect("draw");
            i32::from(image.rgba[0])
        }

        #[test]
        fn offscreen_space_picks_the_half_blend() {
            assert!((red_after(Some(BlendSpace::Srgb)) - 128).abs() <= 1);
            assert!((red_after(Some(BlendSpace::Linear)) - 188).abs() <= 1);
        }

        #[test]
        fn plain_offscreen_blends_as_a_new_rasterizer_does() {
            assert_eq!(red_after(None), red_after(Some(BlendSpace::default())));
            let mut r = CpuRasterizer::with_size((0, 0));
            r.configure(SurfaceInfo::with_size((4, 4), 1.0)).unwrap();
            {
                let mut ctx = r.begin_frame().unwrap();
                half_white(ctx.as_mut()).unwrap();
            }
            r.end_frame().unwrap();
            assert_eq!(i32::from(r.pixels()[0].to_be_bytes()[1]), red_after(None));
        }

        #[test]
        fn window_setting_changes_the_result() {
            let mut r = CpuRasterizer::with_size((0, 0));
            r.configure(SurfaceInfo::with_size((4, 4), 1.0)).unwrap();
            r.set_blend_space(BlendSpace::Srgb);
            {
                let mut ctx = r.begin_frame().unwrap();
                half_white(ctx.as_mut()).unwrap();
            }
            r.end_frame().unwrap();
            assert!((i32::from(r.pixels()[0].to_be_bytes()[1]) - 128).abs() <= 1);
        }

        fn draw_rects(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 2.0, 1.0),
                &Paint::new().color(Color::rgb(255, 0, 0)),
            )?;
            ctx.draw_rect(
                Rect::new(2.0, 1.0, 2.0, 2.0),
                &Paint::new().color(Color::rgba(0, 0, 255, 128)),
            )
        }

        fn pixel(p: &RgbaPixels, x: u32, y: u32) -> [u8; 4] {
            let i = ((y * p.width + x) * 4) as usize;
            [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2], p.rgba[i + 3]]
        }

        #[test]
        fn offscreen_at_scale_two_doubles_physical_size() {
            let p = CpuRasterizer::offscreen((4, 3), 2.0, draw_rects).expect("draw");
            assert_eq!((p.width, p.height), (8, 6));
            assert_eq!(p.rgba.len(), 8 * 6 * 4);
            assert_eq!(pixel(&p, 0, 0), [255, 0, 0, 255]);
            assert_eq!(pixel(&p, 3, 1), [255, 0, 0, 255]);
            assert_eq!(pixel(&p, 4, 2), [0, 0, 255, 128]);
            assert_eq!(pixel(&p, 7, 5), [0, 0, 255, 128]);
            assert_eq!(pixel(&p, 7, 0), [0, 0, 0, 0]);
        }
    }

    #[cfg(test)]
    mod clip {
        use super::*;

        use crate::renderer::{DrawingContext, Renderer};
        use crate::surface::{Surface, SurfaceInfo};
        use aurea_foundation::AureaResult;
        use aurea_raster::geometry::path::FillRule;
        use aurea_raster::geometry::path::Path;
        use aurea_raster::geometry::path::PathCommand;
        use aurea_raster::geometry::point::Point;
        use aurea_raster::geometry::rect::Rect;
        use aurea_raster::paint::BlendMode;
        use aurea_raster::paint::Paint;
        use aurea_raster::paint::PaintStyle;
        use aurea_raster::paint::color::Color;

        type Scene = fn(&mut dyn DrawingContext) -> AureaResult<()>;

        fn poly(points: &[(f32, f32)], closed: bool) -> Path {
            let mut path = Path::new();
            path.fill_rule = FillRule::NonZero;
            for (i, &(x, y)) in points.iter().enumerate() {
                let p = Point::new(x, y);
                path.commands.push(if i == 0 {
                    PathCommand::MoveTo(p)
                } else {
                    PathCommand::LineTo(p)
                });
            }
            if closed {
                path.commands.push(PathCommand::Close);
            }
            path
        }

        fn fill(color: Color) -> Paint {
            Paint::new().color(color)
        }

        fn stroke(color: Color, width: f32) -> Paint {
            Paint::new()
                .color(color)
                .style(PaintStyle::Stroke)
                .stroke_width(width)
        }

        const ROUNDED: [(f32, f32); 8] = [
            (16.0, 8.0),
            (80.0, 8.0),
            (88.0, 16.0),
            (88.0, 80.0),
            (80.0, 88.0),
            (16.0, 88.0),
            (8.0, 80.0),
            (8.0, 16.0),
        ];

        fn rounded_rect_partly_outside(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(20, 30, 40))?;
            ctx.save()?;
            ctx.clip_path(&poly(&ROUNDED, true))?;
            ctx.set_alpha(0.7)?;
            ctx.draw_rect(
                Rect::new(-10.0, 20.0, 80.0, 30.0),
                &fill(Color::rgba(200, 40, 40, 200)),
            )?;
            ctx.restore()
        }

        fn stroke_items(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(20, 30, 40))?;
            ctx.save()?;
            ctx.clip_path(&poly(&[(10.0, 90.0), (48.0, 6.0), (86.0, 90.0)], true))?;
            ctx.draw_round_rect(
                Rect::new(20.0, 30.0, 50.0, 40.0),
                8.0,
                &stroke(Color::rgb(10, 200, 120), 6.0),
            )?;
            ctx.draw_path(
                &poly(
                    &[(0.0, 50.0), (30.0, 20.0), (60.0, 70.0), (96.0, 30.0)],
                    false,
                ),
                &stroke(Color::rgba(255, 255, 255, 180), 4.5),
            )?;
            ctx.restore()
        }

        fn two_items_share_clip(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(20, 30, 40))?;
            ctx.save()?;
            ctx.clip_path(&poly(
                &[(48.0, 4.0), (92.0, 48.0), (48.0, 92.0), (4.0, 48.0)],
                true,
            ))?;
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 96.0, 50.0),
                &fill(Color::rgba(255, 200, 0, 180)),
            )?;
            ctx.draw_circle(Point::new(60.0, 60.0), 30.0, &fill(Color::rgb(0, 120, 255)))?;
            ctx.draw_shadow(
                Rect::new(30.0, 30.0, 30.0, 30.0),
                4.0,
                6.0,
                Color::rgba(0, 0, 0, 160),
            )?;
            ctx.restore()
        }

        fn nested_clips(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(20, 30, 40))?;
            ctx.save()?;
            ctx.clip_path(&poly(&[(0.0, 0.0), (96.0, 0.0), (48.0, 96.0)], true))?;
            ctx.save()?;
            ctx.clip_path(&poly(
                &[(20.0, 20.0), (80.0, 20.0), (80.0, 70.0), (20.0, 70.0)],
                true,
            ))?;
            ctx.set_blend_mode(BlendMode::Multiply)?;
            ctx.draw_rect(
                Rect::new(0.0, 0.0, 96.0, 96.0),
                &fill(Color::rgb(180, 220, 255)),
            )?;
            ctx.restore()?;
            ctx.draw_circle(
                Point::new(48.0, 48.0),
                40.0,
                &fill(Color::rgba(255, 0, 0, 128)),
            )?;
            ctx.restore()
        }

        fn item_outside_clip(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(20, 30, 40))?;
            ctx.save()?;
            ctx.clip_path(&poly(&[(0.0, 0.0), (6.0, 0.0), (0.0, 6.0)], true))?;
            ctx.draw_rect(
                Rect::new(50.0, 50.0, 20.0, 20.0),
                &fill(Color::rgb(255, 0, 0)),
            )?;
            ctx.draw_round_rect(
                Rect::new(40.0, 60.0, 30.0, 30.0),
                10.0,
                &stroke(Color::rgb(0, 255, 0), 5.0),
            )?;
            ctx.restore()
        }

        fn clip_rect_and_path(ctx: &mut dyn DrawingContext) -> AureaResult<()> {
            ctx.clear(Color::rgb(20, 30, 40))?;
            ctx.save()?;
            ctx.clip_rect(Rect::new(5.5, 10.25, 60.0, 70.0))?;
            ctx.clip_path(&poly(&ROUNDED, true))?;
            ctx.set_blend_mode(BlendMode::Multiply)?;
            ctx.draw_path(
                &poly(
                    &[(4.0, 80.0), (30.0, 4.0), (56.0, 80.0), (92.0, 4.0)],
                    false,
                ),
                &stroke(Color::rgb(230, 180, 60), 9.0),
            )?;
            ctx.draw_rect(
                Rect::new(-5.0, -5.0, 40.0, 120.0),
                &fill(Color::rgba(90, 200, 255, 150)),
            )?;
            ctx.restore()
        }

        const SCENES: [Scene; 6] = [
            rounded_rect_partly_outside,
            stroke_items,
            two_items_share_clip,
            nested_clips,
            item_outside_clip,
            clip_rect_and_path,
        ];

        /// FNV-1a over the little-endian bytes of every pixel.
        fn frame(threads: usize, band_min: usize, scene: Scene) -> Vec<u32> {
            let (w, h) = (96, 96);
            let mut r = CpuRasterizer::with_size((w, h));
            r.init(
                Surface::Cpu,
                SurfaceInfo {
                    width: w,
                    height: h,
                    scale_factor: 1.0,
                    pixels: None,
                },
            )
            .expect("init");
            r.set_threads(Some(threads));
            r.band_min = band_min;
            let mut ctx = r.begin_frame().expect("frame");
            scene(&mut *ctx).expect("scene");
            drop(ctx);
            r.end_frame().expect("end");
            r.frame_buffer.clone()
        }

        #[test]
        fn clipped_scenes_match_on_any_number_of_bands() {
            for (i, scene) in SCENES.into_iter().enumerate() {
                let one = frame(1, 1, scene);
                for threads in [2, 3] {
                    assert!(
                        frame(threads, 1, scene) == one,
                        "scene {i}, {threads} bands"
                    );
                }
            }
        }
    }

    #[test]
    fn a_frame_past_u32_pixels_is_not_allocated_up_front() {
        let r = CpuRasterizer::with_size((65_536, 65_536));
        assert!(r.frame_buffer.is_empty());
    }

    #[cfg(test)]
    mod whole {
        //! Pixel tests for the CPU renderer as a whole: transforms, scale, damage and hit tests.

        use crate::cpu::{H, RED, W, assert_px, dump, fill, opaque, px, render, render_scaled};
        use crate::{
            Color, CpuRasterizer, DrawingContext, Image, Paint, Path, PathCommand, Point, Rect,
            Renderer, Sampling, Surface, SurfaceInfo, Transform,
        };
        use alloc::sync::Arc;
        use core::f32::consts::FRAC_PI_2;
        use core::sync::atomic::{AtomicUsize, Ordering};

        #[test]
        fn changing_image_orientation_repaints_equal_bounds() {
            let image = Image::new(
                2,
                2,
                vec![
                    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
                ],
            );
            let mut renderer = CpuRasterizer::with_size((W, H));
            for (angle, translation, expected) in [
                (FRAC_PI_2, (4.0, 2.0), 0xffff0000),
                (-FRAC_PI_2, (2.0, 4.0), 0xffffffff),
            ] {
                {
                    let mut ctx = renderer.begin_frame().unwrap();
                    ctx.set_sampling(Sampling::Nearest).unwrap();
                    ctx.transform(
                        Transform::rotate(angle)
                            .multiply(Transform::translate(translation.0, translation.1)),
                    )
                    .unwrap();
                    ctx.draw_image(&image, Point::new(0.0, 0.0)).unwrap();
                }
                renderer.end_frame().unwrap();
                assert_eq!(
                    renderer.pixels()[2 * W as usize + 3],
                    expected,
                    "orientation must affect the cache key"
                );
            }
        }

        #[test]
        fn a_line_drawn_with_a_fill_paint_redraws_the_same_in_part() {
            // Style stays at fill on purpose. A line strokes either way.
            let (w, h) = (480_u32, 300_u32);
            let scene = |ctx: &mut dyn DrawingContext, moved: f32| {
                ctx.clear(Color::rgb(10, 10, 14)).unwrap();
                let paint = Paint::new()
                    .color(Color::rgb(90, 90, 110))
                    .stroke_width(1.0);
                for i in 0..24 {
                    let i = i as f32;
                    ctx.draw_line(-300.0 + 40.0 * i, 600.0, 200.0 + 9.0 * i, -20.0, &paint)
                        .unwrap();
                    ctx.draw_line(-500.0, 40.0 + 11.0 * i, 900.0, 25.0 + 13.0 * i, &paint)
                        .unwrap();
                }
                ctx.draw_rect(
                    Rect::new(320.0 + moved, 120.0, 12.0, 12.0),
                    &Paint::new().color(Color::rgb(250, 160, 40)),
                )
                .unwrap();
            };
            let frame = |r: &mut CpuRasterizer, moved: f32| {
                {
                    let mut ctx = r.begin_frame().expect("begin_frame");
                    scene(ctx.as_mut(), moved);
                }
                r.end_frame().expect("end_frame");
            };
            let mut partial = CpuRasterizer::with_size((w, h));
            for step in 0..10 {
                frame(&mut partial, step as f32);
            }
            let mut full = CpuRasterizer::with_size((w, h));
            frame(&mut full, 9.0);
            let wrong = partial
                .pixels()
                .iter()
                .zip(full.pixels())
                .filter(|(a, b)| {
                    let (one, two) = (a.to_be_bytes(), b.to_be_bytes());
                    one.iter().zip(two).any(|(x, y)| x.abs_diff(y) > 2)
                })
                .count();
            assert_eq!(wrong, 0);
            let background = full.pixels()[0];
            let lit = full.pixels().iter().filter(|p| **p != background).count();
            assert!(lit > 1000, "the lines are drawn, {lit} pixels");
        }

        #[test]
        fn transforms_compose_innermost_first() {
            let buf = render(|ctx| {
                ctx.translate(8.0, 8.0).expect("translate");
                ctx.scale(2.0, 2.0).expect("scale");
                ctx.draw_rect(Rect::new(0.0, 0.0, 4.0, 4.0), &fill(RED))
                    .expect("draw_rect");
            });

            assert_px(&buf, 8, 8, opaque(RED));
            assert_px(&buf, 15, 15, opaque(RED));
            assert_px(&buf, 7, 7, 0);
            assert_px(&buf, 16, 16, 0);
        }

        #[test]
        fn paths_are_recorded_in_physical_pixels() {
            let mut path = Path::new();
            path.commands
                .push(PathCommand::MoveTo(Point::new(2.0, 2.0)));
            path.commands
                .push(PathCommand::LineTo(Point::new(6.0, 2.0)));
            path.commands
                .push(PathCommand::LineTo(Point::new(6.0, 6.0)));
            path.commands
                .push(PathCommand::LineTo(Point::new(2.0, 6.0)));
            path.commands.push(PathCommand::Close);

            let buf = render_scaled(2.0, |ctx| {
                ctx.draw_path(&path, &fill(RED)).expect("draw_path");
            });

            assert_px(&buf, 8, 8, opaque(RED));
            assert_eq!(
                px(&buf, 2, 2) >> 24,
                0,
                "logical coords should be empty{}",
                dump(&buf)
            );
        }

        #[test]
        fn interactive_paths_hit_test_in_the_same_space_as_the_click() {
            use crate::recording::RecordingContext;
            use crate::{DisplayList, InteractionRegistry, InteractiveId};
            use aurea_foundation::AureaResult;

            let mut path = Path::new();
            path.commands
                .push(PathCommand::MoveTo(Point::new(10.0, 10.0)));
            path.commands
                .push(PathCommand::LineTo(Point::new(20.0, 10.0)));
            path.commands
                .push(PathCommand::LineTo(Point::new(20.0, 20.0)));
            path.commands
                .push(PathCommand::LineTo(Point::new(10.0, 20.0)));
            path.commands.push(PathCommand::Close);

            let mut list = DisplayList::new();
            {
                let mut ctx = RecordingContext::new(&mut list, 64, 64);
                ctx.set_scale_factor(2.0);
                ctx.set_interactive_id(Some(InteractiveId(7)));
                ctx.draw_path(&path, &fill(RED)).expect("draw_path");
            }

            let registry = InteractionRegistry::new();
            let hits = Arc::new(AtomicUsize::new(0));
            let hits_clone = Arc::clone(&hits);
            registry.register_click(
                InteractiveId(7),
                Arc::new(move |_| -> AureaResult<()> {
                    hits_clone.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }),
            );

            registry
                .handle_click(&list, Point::new(30.0, 30.0))
                .expect("handle_click");
            assert_eq!(
                hits.load(Ordering::Relaxed),
                1,
                "click inside the path should hit"
            );

            registry
                .handle_click(&list, Point::new(15.0, 15.0))
                .expect("handle_click");
            assert_eq!(
                hits.load(Ordering::Relaxed),
                1,
                "logical coords are outside the physical path"
            );
        }

        #[test]
        fn a_small_change_leaves_the_rest_of_the_frame_intact() {
            let mut r = CpuRasterizer::with_size((W, H));
            r.init(
                Surface::Cpu,
                SurfaceInfo {
                    width: W,
                    height: H,
                    scale_factor: 1.0,
                    pixels: None,
                },
            )
            .expect("init");

            let paint_scene = |ctx: &mut dyn DrawingContext, marker_x: f32| {
                ctx.clear(Color::rgb(20, 20, 20)).expect("clear");
                ctx.draw_rect(Rect::new(2.0, 2.0, 6.0, 6.0), &fill(Color::rgb(0, 200, 0)))
                    .expect("static");
                ctx.draw_rect(Rect::new(marker_x, 20.0, 2.0, 5.0), &fill(RED))
                    .expect("marker");
            };

            r.set_damage(Some(Rect::new(0.0, 0.0, W as f32, H as f32)));
            {
                let mut ctx = r.begin_frame().expect("begin");
                paint_scene(ctx.as_mut(), 10.0);
            }
            r.end_frame().expect("end");

            {
                let mut ctx = r.begin_frame().expect("begin");
                paint_scene(ctx.as_mut(), 24.0);
            }
            r.end_frame().expect("end");

            let buf: Vec<u32> = r.pixels().to_vec();

            assert_px(&buf, 4, 4, opaque(Color::rgb(0, 200, 0)));
            assert_px(&buf, 24, 22, opaque(RED));
            assert_ne!(
                px(&buf, 10, 22),
                opaque(RED),
                "the old marker should have been painted over{}",
                dump(&buf)
            );
            assert_px(&buf, 28, 28, opaque(Color::rgb(20, 20, 20)));
        }
    }
}
