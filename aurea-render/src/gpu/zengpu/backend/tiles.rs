//! Same-size square images pooled as layers of array textures, so the tiles of a photo share a
//! texture, and a draw call, instead of one texture each. Images drawn smooth keep a mip chain in
//! their layer, which the GPU kernel builds on views of that layer.

use std::sync::Arc;

use aurea_foundation::{AureaError, AureaResult};
use zengpu::hal::{
    Format, GpuDevice, SamplerHandle, TexDim, TextureDesc, TextureHandle, TextureRegion,
    TextureUsage, TextureWrite,
};
use zengpu::native::NativeDevice;

use super::ZenGpuBackend;
use super::context::{PendingMip, Work};
use super::gpu_err;
use super::mip::{MipJob, Mips, mip_levels, upload_levels_batch};
use crate::gpu::PixelFormat;
use crate::gpu::backend::Gpu2dBackend;

/// Set on the slot of a tile: the rest is its id, not a texture table slot.
pub(super) const TILE_BIT: u32 = 1 << 31;

/// Smallest and largest side a tile may have.
const MIN_SIDE: u32 = 128;
const MAX_SIDE: u32 = 1024;
/// Layers a new array starts with, then doubles from.
const FIRST_LAYERS: u32 = 16;
/// Most bytes of one array's base level. A class past it gets a second array.
const ARRAY_BYTES: u64 = 128 << 20;

/// One array texture: `layers` tiles of `side` by `side`, each with `levels` mips.
struct Array {
    side: u32,
    levels: u32,
    texture: TextureHandle,
    slot: u32,
    layers: u32,
    free: Vec<u32>,
    live: u32,
}

#[derive(Clone, Copy)]
struct Tile {
    array: usize,
    layer: u32,
}

/// The array textures a backend holds, and the tiles in their layers.
#[derive(Default)]
pub(super) struct Tiles {
    arrays: Vec<Option<Array>>,
    tiles: Vec<Option<Tile>>,
    spare_ids: Vec<u32>,
}

impl Tiles {
    /// Array textures and tiles alive.
    pub(super) fn counts(&self) -> (usize, usize) {
        (
            self.arrays.iter().flatten().count(),
            self.tiles.iter().flatten().count(),
        )
    }

    /// The array table slot and layer of the tile `slot` names.
    pub(super) fn find(&self, slot: u32) -> Option<(u32, u32)> {
        let tile = (*self.tiles.get((slot & !TILE_BIT) as usize)?)?;
        let array = self.arrays.get(tile.array)?.as_ref()?;
        Some((array.slot, tile.layer))
    }

    fn add(&mut self, tile: Tile) -> u32 {
        let id = match self.spare_ids.pop() {
            Some(id) => {
                self.tiles[id as usize] = Some(tile);
                id
            }
            None => {
                self.tiles.push(Some(tile));
                u32::try_from(self.tiles.len() - 1).expect("fewer than 2^31 tiles")
            }
        };
        TILE_BIT | id
    }

    fn release(&mut self, slot: u32) {
        let id = (slot & !TILE_BIT) as usize;
        let Some(tile) = self.tiles.get_mut(id).and_then(Option::take) else {
            return;
        };
        self.spare_ids.push(slot & !TILE_BIT);
        if let Some(array) = self.arrays[tile.array].as_mut() {
            array.free.push(tile.layer);
            array.live -= 1;
        }
    }
}

/// Bytes of one layer: a tile of `side` and its `levels` mips.
fn layer_bytes(side: u32, levels: u32) -> u64 {
    (0..levels)
        .map(|level| {
            let side = u64::from((side >> level).max(1));
            side * side * 4
        })
        .sum()
}

/// Layers an array of `side` tiles with `levels` mips may hold: 0 when the device cannot pool them.
fn layer_cap(device: &NativeDevice, side: u32, levels: u32) -> u32 {
    if !device.capabilities().transfers.texture_region_write {
        return 0;
    }
    let by_memory = ARRAY_BYTES / layer_bytes(side, levels);
    device
        .limits()
        .max_texture_array_layers
        .min(u32::try_from(by_memory).unwrap_or(u32::MAX))
}

/// The slot of `texture` in the array table. Only Vulkan has one.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn bind_array(
    device: &NativeDevice,
    texture: TextureHandle,
    sampler: SamplerHandle,
) -> Option<u32> {
    device.bind_texture_array(texture, sampler)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn bind_array(_: &NativeDevice, _: TextureHandle, _: SamplerHandle) -> Option<u32> {
    None
}

impl ZenGpuBackend {
    /// Whether an RGBA8 image of this size is drawn from an array layer: square, a power of two
    /// from 128 to 1024, on a device with arrays.
    pub(super) fn tile_class(&self, width: u32, height: u32) -> bool {
        width == height
            && width.is_power_of_two()
            && (MIN_SIDE..=MAX_SIDE).contains(&width)
            && layer_cap(self.context.device(), width, 1) >= 2
    }

    /// Whether such an image keeps its mips in a layer: the GPU builds them on views of the layer,
    /// so it takes a device that mips on the GPU and has room for the whole chain.
    pub(super) fn tile_class_mipmapped(&self, width: u32, height: u32) -> bool {
        self.tile_class(width, height)
            && matches!(
                self.context
                    .mip_path(Format::Rgba8Unorm, mip_levels(width, height)),
                Mips::Gpu(_)
            )
            && layer_cap(self.context.device(), width, mip_levels(width, height)) >= 2
    }

    /// Uploads `images`, each of a tile class, into array layers, with mips if `mipped`. One that
    /// finds no layer gets a texture of its own. Slots in order. On error, nothing uploaded is
    /// left behind.
    pub(super) fn upload_into_tiles(
        &mut self,
        images: &[(u32, u32, &[u8])],
        mipped: bool,
    ) -> AureaResult<Vec<u32>> {
        let class = |w, h| {
            if mipped {
                self.tile_class_mipmapped(w, h)
            } else {
                self.tile_class(w, h)
            }
        };
        if images
            .iter()
            .any(|&(w, h, rgba)| !class(w, h) || rgba.len() != w as usize * h as usize * 4)
        {
            return Err(AureaError::RenderingFailed);
        }
        self.context.collect_uploads().map_err(gpu_err)?;
        let mut slots = Vec::with_capacity(images.len());
        let mut placed = Vec::with_capacity(images.len());
        for &(side, _, rgba) in images {
            let levels = if mipped { mip_levels(side, side) } else { 1 };
            match self.place_tile(side, levels) {
                Some(tile) => {
                    slots.push(self.tiles.add(tile));
                    placed.push(Some((tile, rgba)));
                }
                None => match self.upload(side, side, rgba, levels, PixelFormat::Rgba8) {
                    Ok(slot) => {
                        slots.push(slot);
                        placed.push(None);
                    }
                    Err(e) => {
                        self.evict_all_slots(&slots);
                        return Err(e);
                    }
                },
            }
        }
        if let Err(e) = self.write_tiles(&placed) {
            self.evict_all_slots(&slots);
            return Err(e);
        }
        Ok(slots)
    }

    fn evict_all_slots(&mut self, slots: &[u32]) {
        for &slot in slots {
            self.evict_image(slot);
        }
    }

    /// Writes the pixels of each placed tile: queued for the frame's flush, or with their mips
    /// built on the GPU when the array holds mips.
    fn write_tiles(&self, placed: &[Option<(Tile, &[u8])>]) -> AureaResult<()> {
        let mipped = placed
            .iter()
            .flatten()
            .any(|&(tile, _)| self.tile_array(tile).levels > 1);
        if mipped {
            return self.build_tiles(placed);
        }
        let mut writes = Vec::new();
        let mut textures = Vec::new();
        for &(tile, data) in placed.iter().flatten() {
            let array = self.tile_array(tile);
            textures.push(array.texture);
            writes.push(TextureWrite {
                texture: array.texture,
                region: TextureRegion {
                    layer: tile.layer,
                    ..TextureRegion::rect(0, 0, array.side, array.side)
                },
                data,
                bytes_per_row: array.side * 4,
            });
        }
        if writes.is_empty() {
            return Ok(());
        }
        self.context
            .queue_writes(textures, &writes)
            .map_err(gpu_err)
    }

    /// Writes the placed tiles, which all have mips, in runs with their chains built.
    fn build_tiles(&self, placed: &[Option<(Tile, &[u8])>]) -> AureaResult<()> {
        let jobs: Vec<MipJob<'_>> = placed
            .iter()
            .flatten()
            .map(|&(tile, rgba)| {
                let array = self.tile_array(tile);
                MipJob {
                    texture: array.texture,
                    layer: tile.layer,
                    pooled: true,
                    width: array.side,
                    height: array.side,
                    rgba,
                    levels: array.levels,
                }
            })
            .collect();
        let Some(first) = jobs.first() else {
            return Ok(());
        };
        let Mips::Gpu(pipeline) = self.context.mip_path(Format::Rgba8Unorm, first.levels) else {
            // tiles never take the CPU's chain
            return Err(AureaError::RenderingFailed);
        };
        upload_levels_batch(&self.context, pipeline, &jobs).map_err(gpu_err)
    }

    fn tile_array(&self, tile: Tile) -> &Array {
        self.tiles.arrays[tile.array]
            .as_ref()
            .expect("a placed tile has its array")
    }

    /// A free layer of an array of this class, made or grown as needed. `None` when the device
    /// cannot hold another.
    fn place_tile(&mut self, side: u32, levels: u32) -> Option<Tile> {
        let usable = |a: &Array| a.side == side && a.levels == levels && !a.free.is_empty();
        let found = self
            .tiles
            .arrays
            .iter()
            .position(|a| a.as_ref().is_some_and(usable));
        let index = match found {
            Some(index) => index,
            None => self.add_layers(side, levels)?,
        };
        let array = self.tiles.arrays[index].as_mut()?;
        let layer = array.free.pop()?;
        array.live += 1;
        Some(Tile {
            array: index,
            layer,
        })
    }

    /// Gives the class a free layer: doubles its array below the cap, else starts another.
    fn add_layers(&mut self, side: u32, levels: u32) -> Option<usize> {
        let cap = layer_cap(self.context.device(), side, levels);
        let growing = self.tiles.arrays.iter().position(|a| {
            a.as_ref()
                .is_some_and(|a| a.side == side && a.levels == levels && a.layers < cap)
        });
        match growing {
            Some(index) => self.grow(index, cap).then_some(index),
            None => {
                let layers = FIRST_LAYERS.min(cap);
                let (texture, slot) = self.make_array(side, levels, layers)?;
                let array = Array {
                    side,
                    levels,
                    texture,
                    slot,
                    layers,
                    free: (0..layers).rev().collect(),
                    live: 0,
                };
                let spare = self.tiles.arrays.iter().position(Option::is_none);
                Some(match spare {
                    Some(index) => {
                        self.tiles.arrays[index] = Some(array);
                        index
                    }
                    None => {
                        self.tiles.arrays.push(Some(array));
                        self.tiles.arrays.len() - 1
                    }
                })
            }
        }
    }

    fn make_array(&self, side: u32, levels: u32, layers: u32) -> Option<(TextureHandle, u32)> {
        let device = self.context.device();
        let mut usage =
            TextureUsage::SAMPLED | TextureUsage::TRANSFER_SRC | TextureUsage::TRANSFER_DST;
        if levels > 1 {
            // the mip kernel writes the chain through views of single layers
            usage |= TextureUsage::STORAGE;
        }
        let texture = device
            .create_texture(TextureDesc {
                width: side,
                height: side,
                depth: 1,
                format: Format::Rgba8Unorm,
                usage,
                samples: 1,
                dimension: TexDim::D2,
                mip_levels: levels,
                array_layers: layers,
            })
            .ok()?;
        match bind_array(device, texture, self.sampler) {
            Some(slot) => Some((texture, slot)),
            None => {
                self.context.destroy_image(texture);
                None
            }
        }
    }

    /// Doubles the array at `index`, up to `cap` layers, keeping its tiles where they are.
    fn grow(&mut self, index: usize, cap: u32) -> bool {
        let Some(old) = self.tiles.arrays[index].as_ref() else {
            return false;
        };
        let (side, levels, from) = (old.side, old.levels, old.layers);
        let layers = (from * 2).min(cap);
        let Some((texture, slot)) = self.make_array(side, levels, layers) else {
            return false;
        };
        let old_texture = old.texture;
        let copied = self
            .context
            .device()
            .copy_texture_layers(old_texture, texture, from);
        let Ok(copy) = copied else {
            self.context.destroy_image(texture);
            return false;
        };
        // the old texture goes when the copy has read it
        self.context
            .track_work(old_texture, PendingMip::new(Work::Transfer(Arc::new(copy))));
        self.context.destroy_image(old_texture);
        let array = self.tiles.arrays[index].as_mut().expect("checked above");
        array.texture = texture;
        array.slot = slot;
        array.layers = layers;
        array.free.extend((from..layers).rev());
        true
    }

    /// Frees the layer of the tile `slot` names.
    pub(super) fn evict_tile(&mut self, slot: u32) {
        self.tiles.release(slot);
    }

    /// Gives back the arrays with no tile in them.
    pub(super) fn trim_tiles(&mut self) {
        for entry in &mut self.tiles.arrays {
            if entry.as_ref().is_some_and(|a| a.live == 0)
                && let Some(array) = entry.take()
            {
                self.context.destroy_image(array.texture);
            }
        }
    }

    /// Destroys every array, for the end of the backend.
    pub(super) fn destroy_tiles(&mut self) {
        for array in self.tiles.arrays.drain(..).flatten() {
            self.context.destroy_image(array.texture);
        }
        self.tiles.tiles.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zengpu::hal::GpuDevice;

    use super::super::{ZenGpuContext, ZenGpuRenderer};
    use crate::cpu::CpuRasterizer;
    use crate::gpu::GpuCacheLimits;
    use crate::renderer::{DrawingContext, FrameOutcome, Renderer};
    use crate::surface::{Surface as RenderSurface, SurfaceInfo};
    use crate::types::{Image, Sampling};
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::color::Color;

    const SIDE: u32 = 128;
    const COLS: u32 = 5;
    const WIDTH: u32 = COLS * SIDE;
    const HEIGHT: u32 = 4 * SIDE;

    /// A tile whose pixels vary by `seed` and position.
    fn tile(seed: u8) -> Image {
        let data = (0..SIDE * SIDE)
            .flat_map(|i| {
                let (x, y) = (
                    u8::try_from(i % SIDE).unwrap(),
                    u8::try_from(i / SIDE).unwrap(),
                );
                [
                    seed.wrapping_mul(37).wrapping_add(x),
                    seed.wrapping_mul(91).wrapping_add(y),
                    seed.wrapping_mul(53),
                    255,
                ]
            })
            .collect();
        Image::new((SIDE, SIDE), data)
    }

    fn draw(ctx: &mut dyn DrawingContext, tiles: &[Image], sampling: Sampling, scale: f32) {
        ctx.clear(Color::rgb(20, 20, 24)).unwrap();
        ctx.set_sampling(sampling).unwrap();
        let side = SIDE as f32 * scale;
        for (i, image) in (0u32..).zip(tiles) {
            let at = Rect::new(
                (i % COLS) as f32 * SIDE as f32,
                (i / COLS) as f32 * SIDE as f32,
                side,
                side,
            );
            ctx.draw_image_rect(image, at).unwrap();
        }
    }

    /// A renderer, or `None` when the device has no texture arrays.
    fn renderer() -> Option<ZenGpuRenderer> {
        let context = Arc::new(ZenGpuContext::new().ok()?);
        if context.device().limits().max_texture_array_layers < 2 {
            return None;
        }
        Some(ZenGpuRenderer::offscreen(context, (WIDTH, HEIGHT), 1.0).unwrap())
    }

    /// Draws `tiles` on `gpu` and on the CPU, and returns the largest channel difference.
    fn against_cpu(
        gpu: &mut ZenGpuRenderer,
        tiles: &[Image],
        sampling: Sampling,
        scale: f32,
    ) -> u32 {
        let mut cpu = CpuRasterizer::with_size((WIDTH, HEIGHT));
        cpu.init(
            RenderSurface::Cpu,
            SurfaceInfo::with_size((WIDTH, HEIGHT), 1.0),
        )
        .unwrap();
        draw(&mut *cpu.begin_frame().unwrap(), tiles, sampling, scale);
        cpu.end_frame().unwrap();
        draw(&mut *gpu.begin_frame().unwrap(), tiles, sampling, scale);
        assert_eq!(gpu.end_frame().unwrap(), FrameOutcome::Presented);
        let want = cpu.frame_output().expect("cpu").words().to_vec();
        let got = gpu.frame_output().expect("gpu").words().to_vec();
        got.iter()
            .zip(&want)
            .flat_map(|(&g, &w)| {
                (0..4).map(move |k| ((g >> (8 * k)) & 0xFF).abs_diff((w >> (8 * k)) & 0xFF))
            })
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn tiles_in_layers_draw_as_the_cpu_does() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        let tiles: Vec<Image> = (0..6).map(tile).collect();
        let worst = against_cpu(&mut gpu, &tiles, Sampling::Nearest, 1.0);
        assert!(worst <= 2, "{worst}");
        assert_eq!(gpu.backend().tile_count(), 6);
        assert_eq!(gpu.backend().device_textures(), 1);
        // smooth draws want mips: the tiles move to an array that holds them
        for scale in [1.0, 0.5] {
            let worst = against_cpu(&mut gpu, &tiles, Sampling::Smooth, scale);
            assert!(worst <= 3, "smooth at {scale}: {worst}");
        }
        assert_eq!(gpu.backend().tile_count(), 6);
        // the plain array is left empty, beside the one with mips
        assert_eq!(gpu.backend().device_textures(), 2);
    }

    #[test]
    fn smooth_tiles_new_to_the_cache_draw_as_the_cpu_does_in_one_run() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        let tiles: Vec<Image> = (0..12).map(tile).collect();
        for scale in [1.0, 0.5] {
            let worst = against_cpu(&mut gpu, &tiles, Sampling::Smooth, scale);
            assert!(worst <= 3, "smooth at {scale}: {worst}");
        }
        assert_eq!(gpu.backend().tile_count(), 12);
        assert_eq!(gpu.backend().device_textures(), 1);
        assert_eq!(gpu.backend().draw_runs(), 1);
    }

    #[test]
    fn an_array_with_mips_grows_and_keeps_every_level() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        let tiles: Vec<Image> = (0..20).map(tile).collect();
        let first = against_cpu(&mut gpu, &tiles[..10], Sampling::Smooth, 0.5);
        assert!(first <= 3, "{first}");
        // past the first sixteen layers, with the first ten built and drawn small
        let grown = against_cpu(&mut gpu, &tiles, Sampling::Smooth, 0.5);
        assert!(grown <= 3, "{grown}");
        assert_eq!(gpu.backend().tile_count(), 20);
        assert_eq!(gpu.backend().device_textures(), 1);
    }

    #[test]
    fn tile_layers_reused_while_mips_build_stay_correct() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        gpu.set_gpu_cache_limits(GpuCacheLimits {
            max_textures: 2,
            max_bytes: 256 << 20,
        });
        for round in 0..6u8 {
            let tiles = [tile(2 * round), tile(2 * round + 1)];
            let worst = against_cpu(&mut gpu, &tiles, Sampling::Smooth, 0.5);
            assert!(worst <= 3, "round {round}: {worst}");
            assert_eq!(gpu.backend().tile_count(), 2);
        }
    }

    #[test]
    fn a_tile_evicted_hands_its_layer_to_the_next() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        gpu.set_gpu_cache_limits(GpuCacheLimits {
            max_textures: 2,
            max_bytes: 256 << 20,
        });
        for round in 0..3u8 {
            let tiles = [tile(2 * round), tile(2 * round + 1)];
            let worst = against_cpu(&mut gpu, &tiles, Sampling::Nearest, 1.0);
            assert!(worst <= 2, "round {round}: {worst}");
            assert_eq!(gpu.backend().tile_count(), 2);
        }
    }

    #[test]
    fn an_array_grown_past_its_first_layers_keeps_the_old_tiles() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        let tiles: Vec<Image> = (0..20).map(tile).collect();
        let first = against_cpu(&mut gpu, &tiles[..10], Sampling::Nearest, 1.0);
        assert!(first <= 2, "{first}");
        // the next ten take the array past its sixteen layers, with ten written
        let grown = against_cpu(&mut gpu, &tiles, Sampling::Nearest, 1.0);
        assert!(grown <= 2, "{grown}");
        assert_eq!(gpu.backend().tile_count(), 20);
        assert_eq!(gpu.backend().device_textures(), 1);
    }

    #[test]
    fn tiles_in_one_array_draw_in_one_run() {
        let Some(mut gpu) = renderer() else {
            return;
        };
        let tiles: Vec<Image> = (0..12).map(tile).collect();
        against_cpu(&mut gpu, &tiles, Sampling::Nearest, 1.0);
        assert_eq!(gpu.backend().draw_runs(), 1);
    }
}
