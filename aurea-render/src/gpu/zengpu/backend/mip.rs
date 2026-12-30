//! Mip chains for images: built on the GPU when it can, else on the CPU.

use std::collections::HashSet;
use std::iter::once;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SendError, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use aurea_raster::image::downsample::area_downsample;
use zengpu::hal::{
    Bindings, DispatchOp, GpuDevice, GpuError, Op, PipelineHandle, Point, Queue, Scalar,
    TextureHandle, TextureRegion, TextureWrite,
};
use zengpu::native::NativeDevice;

use super::context::{PendingMip, Work, ZenGpuContext, locked, track_upload};

/// Who builds an image's mips: the CPU, or the GPU kernel with its pipeline.
#[derive(Clone, Copy)]
pub(super) enum Mips {
    Cpu,
    Gpu(PipelineHandle),
}

/// GPU mip builds that failed and fell back to the CPU.
#[cfg(test)]
static GPU_MIP_FALLBACKS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn upload_levels(
    context: &ZenGpuContext,
    texture: TextureHandle,
    width: u32,
    height: u32,
    rgba: &[u8],
    levels: u32,
    mips: Mips,
) -> Result<(), GpuError> {
    context.cancel_cpu_mips(texture);
    context.collect_uploads()?;
    let device = context.device();
    if let Mips::Gpu(pipeline) = mips {
        // Keep views stable while planning another update to this image. The newest
        // submission owns their lifetime because all updates use the same queue.
        let mut jobs = locked(&context.mip_jobs);
        let built = gpu_mip_chain(device, pipeline, texture, width, height, rgba, levels);
        if let Ok(job) = built {
            track_upload(&mut jobs, texture, job);
            return Ok(());
        }
        #[cfg(test)]
        GPU_MIP_FALLBACKS.fetch_add(1, Ordering::Relaxed);
    }
    upload_cpu_levels(context, texture, width, height, rgba, levels)
}

/// Writes the base level and cheap stand-ins for the rest, so the texture draws at once, then
/// has a worker filter the real levels. [`land_cpu_mips`] queues them when they are done.
fn upload_cpu_levels(
    context: &ZenGpuContext,
    texture: TextureHandle,
    width: u32,
    height: u32,
    rgba: &[u8],
    levels: u32,
) -> Result<(), GpuError> {
    let device = context.device();
    let stand_ins = decimated_chain(width, height, rgba, levels);
    if device.capabilities().transfers.texture_region_write {
        let data = once(rgba).chain(stand_ins.iter().map(Vec::as_slice));
        context.queue_writes([texture], &level_writes(texture, width, height, 0, data))?;
    } else {
        device.upload_texture_data(texture, rgba)?;
        for (mip, level) in (1..).zip(&stand_ins) {
            match device.upload_texture_data_region(texture, mip, 0, level) {
                Ok(()) => {}
                Err(GpuError::UnsupportedFeatures(_)) if mip == 1 => {
                    return device.generate_mipmaps(texture);
                }
                Err(e) => return Err(e),
            }
        }
    }
    if levels > 1 {
        spawn_cpu_mips(context, texture, width, height, rgba, levels);
    }
    Ok(())
}

/// Writes of `data`, the levels from `first` down, each the size its level has.
fn level_writes<'a>(
    texture: TextureHandle,
    width: u32,
    height: u32,
    first: u32,
    data: impl IntoIterator<Item = &'a [u8]>,
) -> Vec<TextureWrite<'a>> {
    data.into_iter()
        .zip(first..)
        .map(|(data, mip)| {
            let (lw, lh) = ((width >> mip).max(1), (height >> mip).max(1));
            TextureWrite {
                texture,
                region: TextureRegion {
                    mip_level: mip,
                    ..TextureRegion::rect(0, 0, lw, lh)
                },
                data,
                bytes_per_row: lw * 4,
            }
        })
        .collect()
}

/// The levels below `rgba`, `levels - 1` of them, each every other texel of the one above. They
/// stand in for the filtered levels while those are being made.
fn decimated_chain(width: u32, height: u32, rgba: &[u8], levels: u32) -> Vec<Vec<u8>> {
    let mut chain: Vec<Vec<u8>> = Vec::with_capacity(levels.saturating_sub(1) as usize);
    let (mut w, mut h) = (width as usize, height as usize);
    for _ in 1..levels {
        let (dw, dh) = ((w >> 1).max(1), (h >> 1).max(1));
        let src = chain.last().map_or(rgba, Vec::as_slice);
        let mut level = Vec::with_capacity(dw * dh * 4);
        for y in 0..dh {
            let row = &src[(y * 2).min(h - 1) * w * 4..][..w * 4];
            for x in 0..dw {
                let at = (x * 2).min(w - 1) * 4;
                level.extend_from_slice(&row[at..at + 4]);
            }
        }
        chain.push(level);
        (w, h) = (dw, dh);
    }
    chain
}

/// The levels below `rgba`, `levels - 1` of them, each area filtered from the one above. Stops
/// early once `cancelled` is set.
fn cpu_chain(
    width: u32,
    height: u32,
    rgba: &[u8],
    levels: u32,
    cancelled: &AtomicBool,
) -> Result<Vec<Vec<u8>>, GpuError> {
    let mut chain = Vec::with_capacity(levels.saturating_sub(1) as usize);
    let (mut w, mut h) = (width, height);
    for _ in 1..levels {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let (dw, dh) = ((w >> 1).max(1), (h >> 1).max(1));
        let level = area_downsample(chain.last().map_or(rgba, Vec::as_slice), (w, h), (dw, dh))
            .map_err(|_| GpuError::Backend("CPU mip filtering failed".into()))?;
        chain.push(level);
        (w, h) = (dw, dh);
    }
    Ok(chain)
}

/// Work for the mip thread.
pub(super) type Task = Box<dyn FnOnce() + Send>;

/// Mips a worker filters for one texture, handed over through `slot`.
pub(super) struct CpuMips {
    slot: Arc<CpuSlot>,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct CpuSlot {
    done: Mutex<Option<Result<Vec<Vec<u8>>, GpuError>>>,
    cancelled: AtomicBool,
}

impl CpuMips {
    pub(super) fn cancel(&self) {
        self.slot.cancelled.store(true, Ordering::Relaxed);
    }

    /// Whether the worker has finished.
    pub(super) fn is_done(&self) -> bool {
        locked(&self.slot.done).is_some()
    }
}

/// Starts filtering `rgba`'s mips on the context's worker thread, for `texture` whose earlier
/// pending mips, if any, are dropped. Without a thread the filter runs here.
fn spawn_cpu_mips(
    context: &ZenGpuContext,
    texture: TextureHandle,
    width: u32,
    height: u32,
    rgba: &[u8],
    levels: u32,
) {
    let slot = Arc::new(CpuSlot::default());
    let (theirs, pixels) = (Arc::clone(&slot), rgba.to_vec());
    let wakers = Arc::clone(&context.wakers);
    let task: Task = Box::new(move || {
        let chain = cpu_chain(width, height, &pixels, levels, &theirs.cancelled);
        *locked(&theirs.done) = Some(chain);
        if !theirs.cancelled.load(Ordering::Relaxed) {
            wakers.wake();
        }
    });
    let mut worker = locked(&context.mip_worker);
    // a send only fails once the thread is gone: then it is started again
    let task = match worker.as_ref() {
        Some(queue) => queue.send(task).err().map(|SendError(task)| task),
        None => Some(task),
    };
    if let Some(task) = task {
        let (queue, jobs) = channel::<Task>();
        let started = thread::Builder::new()
            .name("aurea-mips".into())
            .spawn(move || jobs.iter().for_each(|job| job()));
        match started {
            Ok(_) => {
                let _ = queue.send(task);
                *worker = Some(queue);
            }
            Err(e) => {
                log::warn!("mip worker: {e}");
                task();
            }
        }
    }
    locked(&context.cpu_mips).insert(
        texture,
        CpuMips {
            slot,
            width,
            height,
        },
    );
}

/// Queues the levels the worker finished since the last call. A texture written anew meanwhile
/// has no entry left, so stale levels are never written.
pub(super) fn land_cpu_mips(context: &ZenGpuContext) -> Result<(), GpuError> {
    let mut pending = locked(&context.cpu_mips);
    let ready: Vec<TextureHandle> = pending
        .iter()
        .filter(|(_, mips)| locked(&mips.slot.done).is_some())
        .map(|(&texture, _)| texture)
        .collect();
    let device = context.device();
    let mut failed = None;
    for texture in ready {
        let Some(mips) = pending.remove(&texture) else {
            continue;
        };
        let Some(chain) = locked(&mips.slot.done).take() else {
            continue;
        };
        let chain = match chain {
            Ok(chain) => chain,
            Err(e) => {
                failed = Some(e);
                continue;
            }
        };
        let (width, height) = (mips.width, mips.height);
        let landed = if device.capabilities().transfers.texture_region_write {
            let data = chain.iter().map(Vec::as_slice);
            let writes = level_writes(texture, width, height, 1, data);
            context.queue_writes([texture], &writes)
        } else {
            (1..).zip(&chain).try_for_each(|(mip, level)| {
                device.upload_texture_data_region(texture, mip, 0, level)
            })
        };
        match landed {
            Ok(()) => {
                context.landings.fetch_add(1, Ordering::Release);
            }
            Err(e) => failed = Some(e),
        }
    }
    failed.map_or(Ok(()), Err)
}

/// One image of a batch for [`upload_levels_batch`]: where it lives, its size, pixels and level
/// count.
pub(super) struct MipJob<'a> {
    pub(super) texture: TextureHandle,
    /// The layer of a tile array. Plain textures have layer 0 and `pooled` false.
    pub(super) layer: u32,
    pub(super) pooled: bool,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rgba: &'a [u8],
    pub(super) levels: u32,
}

impl MipJob<'_> {
    /// Level views the build makes: one per level, but the first of layer 0, the texture's own.
    fn views(&self) -> u32 {
        self.levels - u32::from(self.layer == 0)
    }

    /// Hands back the views of a pooled layer, once nothing in flight uses them.
    fn release_views(&self, device: &NativeDevice) {
        if self.pooled {
            let _ = device.release_storage_layer(self.texture, self.layer);
        }
    }
}

/// Level views one batch plans at most. The device has 256 for all pending mip builds.
const VIEWS_PER_BATCH: u32 = 128;

/// Writes the base levels and builds every mip chain on the GPU, a write and a batch for each
/// run of images within [`VIEWS_PER_BATCH`] level views. The device must write texture regions.
/// On error the caller destroys the textures.
pub(super) fn upload_levels_batch(
    context: &ZenGpuContext,
    pipeline: PipelineHandle,
    batch: &[MipJob<'_>],
) -> Result<(), GpuError> {
    let mut rest = batch;
    while !rest.is_empty() {
        let mut views = 0;
        let take = rest
            .iter()
            .take_while(|job| {
                views += job.views();
                views <= VIEWS_PER_BATCH
            })
            .count()
            .max(1);
        let (run, tail) = rest.split_at(take);
        // a write per run lets the GPU take one run while the next is staged
        let upload = write_bases(context, run)?;
        if build_run(context, pipeline, run, upload.as_ref()).is_err() {
            // the views of earlier runs may fill the table: let them finish and retry
            drain_uploads(context)?;
            // the failed try may have made views no work holds
            for job in run {
                job.release_views(context.device());
            }
            build_run(context, pipeline, run, upload.as_ref())?;
        }
        rest = tail;
    }
    Ok(())
}

/// Writes the base levels of `run`. Builds are compute work, which does not flush the queue,
/// so the writes go out now.
fn write_bases(context: &ZenGpuContext, run: &[MipJob<'_>]) -> Result<Option<Work>, GpuError> {
    context.collect_uploads()?;
    let writes: Vec<TextureWrite<'_>> = run
        .iter()
        .map(|job| TextureWrite {
            texture: job.texture,
            region: TextureRegion {
                layer: job.layer,
                ..TextureRegion::rect(0, 0, job.width, job.height)
            },
            data: job.rgba,
            bytes_per_row: job.width * 4,
        })
        .collect();
    let device = context.device();
    device.queue_texture_writes(&writes)?;
    Ok(device
        .flush_texture_writes()?
        .map(|work| Work::Transfer(Arc::new(work))))
}

/// Waits for every pending upload, then releases what they held.
fn drain_uploads(context: &ZenGpuContext) -> Result<(), GpuError> {
    for job in locked(&context.mip_jobs).values() {
        job.work.wait(context.device())?;
    }
    context.collect_uploads().map(drop)
}

/// One build batch for `run`, whose base levels `upload` wrote. Nothing is tracked on error.
fn build_run(
    context: &ZenGpuContext,
    pipeline: PipelineHandle,
    run: &[MipJob<'_>],
    upload: Option<&Work>,
) -> Result<(), GpuError> {
    context.collect_uploads()?;
    let device = context.device();
    // The lock keeps the level views alive while the batch is planned.
    let mut jobs = locked(&context.mip_jobs);
    let built = build_mip_batch(device, pipeline, run);
    let work = match built {
        Ok(point) => Work::Kernels(point),
        Err(e) => {
            // the write must be done before the caller destroys the textures
            if let Some(upload) = upload {
                let _ = upload.wait(device);
            }
            return Err(e);
        }
    };
    // an array of tiles is tracked once, however many of its layers the run builds
    let mut tracked = HashSet::new();
    for image in run.iter().filter(|image| tracked.insert(image.texture)) {
        let job = PendingMip {
            dependencies: upload.cloned().into_iter().collect(),
            ..PendingMip::new(work.clone())
        };
        track_upload(&mut jobs, image.texture, job);
    }
    context.hold_layer_views(
        run.iter()
            .filter(|job| job.pooled)
            .map(|job| (job.texture, job.layer)),
        work,
    );
    Ok(())
}

fn build_mip_batch(
    device: &NativeDevice,
    pipeline: PipelineHandle,
    batch: &[MipJob<'_>],
) -> Result<Point, GpuError> {
    let mut levels_to_build = Vec::new();
    for job in batch {
        let (mut w, mut h) = (job.width, job.height);
        for mip in 1..job.levels {
            let (dw, dh) = ((w >> 1).max(1), (h >> 1).max(1));
            let images = [
                device.storage_layer_level(job.texture, job.layer, mip - 1)?,
                device.storage_layer_level(job.texture, job.layer, mip)?,
            ];
            let scalars = [
                Scalar::F32(w as f32 / dw as f32),
                Scalar::F32(h as f32 / dh as f32),
            ];
            levels_to_build.push((images, scalars, [dw.div_ceil(8), dh.div_ceil(8), 1]));
            (w, h) = (dw, dh);
        }
    }
    let ops: Vec<_> = levels_to_build
        .iter()
        .map(|(images, scalars, grid)| {
            Op::Dispatch(DispatchOp {
                pipeline,
                bindings: Bindings {
                    images,
                    scalars,
                    ..Default::default()
                },
                grid: *grid,
            })
        })
        .collect();
    device.submit(Queue::Main, &ops, &[])
}

/// Upload level 0 without a host wait, then build all dependent levels in one batch.
/// The batch's barriers make each level visible to the next. The caller retains
/// its submission and level views until completion, including after image drop.
fn gpu_mip_chain(
    device: &NativeDevice,
    pipeline: PipelineHandle,
    texture: TextureHandle,
    width: u32,
    height: u32,
    rgba: &[u8],
    levels: u32,
) -> Result<PendingMip, GpuError> {
    let upload = if device.capabilities().transfers.texture_region_write {
        let written = device.write_textures(&[TextureWrite {
            texture,
            region: TextureRegion::rect(0, 0, width, height),
            data: rgba,
            bytes_per_row: width * 4,
        }])?;
        Some(Work::Transfer(Arc::new(written)))
    } else {
        device.upload_texture_data(texture, rgba)?;
        None
    };
    let mut levels_to_build = Vec::with_capacity(levels.saturating_sub(1) as usize);
    let (mut w, mut h) = (width, height);
    for mip in 1..levels {
        let (dw, dh) = ((w >> 1).max(1), (h >> 1).max(1));
        let images = [
            device.storage_level(texture, mip - 1)?,
            device.storage_level(texture, mip)?,
        ];
        let scalars = [
            Scalar::F32(w as f32 / dw as f32),
            Scalar::F32(h as f32 / dh as f32),
        ];
        levels_to_build.push((images, scalars, [dw.div_ceil(8), dh.div_ceil(8), 1]));
        (w, h) = (dw, dh);
    }
    let ops: Vec<_> = levels_to_build
        .iter()
        .map(|(images, scalars, grid)| {
            Op::Dispatch(DispatchOp {
                pipeline,
                bindings: Bindings {
                    images,
                    scalars,
                    ..Default::default()
                },
                grid: *grid,
            })
        })
        .collect();
    let work = device.submit(Queue::Main, &ops, &[])?;
    Ok(PendingMip {
        dependencies: upload.into_iter().collect(),
        ..PendingMip::new(Work::Kernels(work))
    })
}

pub(super) fn mip_levels(width: u32, height: u32) -> u32 {
    u32::BITS - width.max(height).max(1).leading_zeros()
}

#[cfg(test)]
mod tests {
    use super::super::image::ZenGpuImage;
    use super::*;
    use crate::renderer::FrameWaker;
    use crate::types::{GpuTexture, Image, Sampling};
    use aurea_raster::image::downsample::area_downsample;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use zengpu::hal::Format;

    #[test]
    fn area_mips_cover_odd_edges_without_darkening_clear_texels() {
        let src = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
        assert_eq!(
            area_downsample(&src, (3, 1), (1, 1)).unwrap(),
            [85, 85, 85, 255]
        );
        let src = [255, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(
            area_downsample(&src, (2, 1), (1, 1)).unwrap(),
            [255, 255, 255, 128]
        );
        assert_eq!(area_downsample(&[0; 16], (2, 2), (1, 1)).unwrap(), [0; 4]);
    }

    #[test]
    fn smooth_images_carry_area_filtered_mips() {
        use zengpu::hal::{BufferDesc, BufferUsage, MemoryUsage};
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let image = Image::new((3, 1), vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]);
        let owned = context
            .upload_image(&image, Sampling::Smooth)
            .expect("upload");
        let device = context.device();
        let buffer = device
            .create_buffer(BufferDesc {
                size: 12,
                usage: BufferUsage::READBACK | BufferUsage::TRANSFER_DST,
                memory: MemoryUsage::Readback,
            })
            .expect("buffer");
        let read = |mip_level: u32, width: u32| {
            let region = TextureRegion {
                mip_level,
                ..TextureRegion::rect(0, 0, width, 1)
            };
            device
                .copy_texture_region_to_buffer(
                    owned.texture().zengpu(),
                    region,
                    buffer,
                    0,
                    width * 4,
                )
                .expect("copy")
                .wait(Duration::MAX)
                .expect("wait");
            device
                .read_buffer(buffer, 0, u64::from(width) * 4)
                .expect("read")
        };
        assert_eq!(read(0, 3), &image.data[..]);
        assert_eq!(read(1, 1), [85, 85, 85, 255]);
        device.destroy_buffer(buffer);
    }

    /// `area_downsample`'s chain down to one texel, as `upload_levels` builds it on the CPU.
    fn cpu_chain(width: u32, height: u32, rgba: &[u8], levels: u32) -> Vec<Vec<u8>> {
        let mut chain = vec![rgba.to_vec()];
        let (mut w, mut h) = (width, height);
        for _ in 1..levels {
            let (dw, dh) = ((w >> 1).max(1), (h >> 1).max(1));
            let next =
                area_downsample(chain.last().expect("level"), (w, h), (dw, dh)).expect("CPU mip");
            chain.push(next);
            (w, h) = (dw, dh);
        }
        chain
    }

    fn read_mip(
        device: &NativeDevice,
        texture: TextureHandle,
        level: u32,
        w: u32,
        h: u32,
    ) -> Vec<u8> {
        use zengpu::hal::{BufferDesc, BufferUsage, MemoryUsage};
        let len = u64::from(w) * u64::from(h) * 4;
        let buffer = device
            .create_buffer(BufferDesc {
                size: len,
                usage: BufferUsage::READBACK | BufferUsage::TRANSFER_DST,
                memory: MemoryUsage::Readback,
            })
            .expect("buffer");
        let region = TextureRegion {
            mip_level: level,
            ..TextureRegion::rect(0, 0, w, h)
        };
        device
            .copy_texture_region_to_buffer(texture, region, buffer, 0, w * 4)
            .expect("copy")
            .wait(Duration::MAX)
            .expect("wait");
        let bytes = device.read_buffer(buffer, 0, len).expect("read");
        device.destroy_buffer(buffer);
        bytes
    }

    /// Builds `rgba`'s mips on the GPU and checks each level byte for byte against the CPU chain.
    fn assert_gpu_mips_match_cpu(
        context: &Arc<ZenGpuContext>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) {
        let image = Image::new((width, height), rgba);
        let owned = context
            .upload_image(&image, Sampling::Smooth)
            .expect("upload");
        assert!(matches!(owned.mips, Mips::Gpu(_)), "mips built on the GPU");
        let expected = cpu_chain(width, height, &image.data, owned.levels);
        let (mut w, mut h) = (width, height);
        for (level, want) in expected.iter().enumerate() {
            let level = u32::try_from(level).expect("mip level");
            let got = read_mip(context.device(), owned.texture().zengpu(), level, w, h);
            // The driver fuses the GPU's `sum + p * a` into an FMA, which can move an exact
            // rounding tie by one step. The CPU chain is the reference, so only ±1 is allowed.
            let max_diff = got
                .iter()
                .zip(want)
                .map(|(g, c)| g.abs_diff(*c))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "{width}x{height} mip {level}: max diff {max_diff} from the CPU"
            );
            (w, h) = ((w >> 1).max(1), (h >> 1).max(1));
        }
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    fn gpu_mips_match_the_cpu_chain() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        if matches!(context.mip_path(Format::Rgba8Unorm, 2), Mips::Cpu) {
            return;
        }
        let (w, h) = (64u32, 64u32);
        let gradient: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8, 255]
            })
            .collect();
        assert_gpu_mips_match_cpu(&context, w, h, gradient);

        let (w, h) = (37u32, 23u32);
        let edges: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let a = if (x / 5 + y / 4) % 3 == 0 {
                    0
                } else {
                    ((x * 37 + y * 91) % 256) as u8
                };
                [
                    ((x * 7 + 3) % 256) as u8,
                    (y * 11 % 256) as u8,
                    (x * y % 256) as u8,
                    a,
                ]
            })
            .collect();
        assert_gpu_mips_match_cpu(&context, w, h, edges);

        let column: Vec<u8> = (0..8u32)
            .flat_map(|y| {
                [
                    (y * 30) as u8,
                    200 - (y * 20) as u8,
                    7,
                    (y * 45 % 256) as u8,
                ]
            })
            .collect();
        assert_gpu_mips_match_cpu(&context, 1, 8, column);

        let mut seed = 0x2545_f491u32;
        for (w, h) in [(101u32, 77u32), (255, 3), (1000, 999), (513, 257)] {
            let noise: Vec<u8> = (0..w * h * 4)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed >> 11) as u8
                })
                .collect();
            assert_gpu_mips_match_cpu(&context, w, h, noise);
        }
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    fn many_gpu_mipmapped_images_stay_on_the_gpu() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        if matches!(context.mip_path(Format::Rgba8Unorm, 2), Mips::Cpu) {
            return;
        }
        let before = GPU_MIP_FALLBACKS.load(Ordering::Relaxed);
        let (w, h) = (512u32, 512u32);
        let images: Vec<ZenGpuImage> = (0..100u32)
            .map(|n| {
                let data: Vec<u8> = (0..w * h)
                    .flat_map(|i| {
                        let (x, y) = (i % w, i / w);
                        [(x + n) as u8, (y * 2) as u8, n as u8, 255]
                    })
                    .collect();
                let owned = context
                    .upload_image(&Image::new((w, h), data), Sampling::Smooth)
                    .expect("upload");
                assert!(matches!(owned.mips, Mips::Gpu(_)), "image {n} on the GPU");
                owned
            })
            .collect();
        assert_eq!(images.len(), 100);
        assert_eq!(
            GPU_MIP_FALLBACKS.load(Ordering::Relaxed),
            before,
            "no image fell back to CPU mips"
        );
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    fn a_batch_of_mipmapped_images_matches_the_single_uploads() {
        use super::super::ZenGpuRenderer;
        use crate::gpu::Gpu2dBackend;
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let mut gpu = ZenGpuRenderer::offscreen(Arc::clone(&context), (8, 8), 1.0).unwrap();
        // the 1x1 has no mips and takes the single path inside the batch
        let sizes = [(64u32, 64u32), (37, 23), (1, 8), (1, 1), (100, 3)];
        let images: Vec<(u32, u32, Vec<u8>)> = sizes
            .iter()
            .enumerate()
            .map(|(n, &(w, h))| {
                let data = (0..w * h * 4)
                    .map(|i| (i.wrapping_mul(31).wrapping_add(n as u32 * 77) >> 1) as u8)
                    .collect();
                (w, h, data)
            })
            .collect();
        let refs: Vec<(u32, u32, &[u8])> = images
            .iter()
            .map(|(w, h, data)| (*w, *h, data.as_slice()))
            .collect();
        let backend = gpu.backend_mut();
        let batch = backend.upload_images_mipmapped(&refs).expect("batch");
        assert_eq!(batch.len(), refs.len());
        for (&(w, h, data), &slot) in refs.iter().zip(&batch) {
            let single = backend.upload_image_mipmapped(w, h, data).expect("single");
            if mip_levels(w, h) == 1 {
                continue;
            }
            let (a, b) = (backend.slot_textures[&slot], backend.slot_textures[&single]);
            for level in 0..mip_levels(w, h) {
                let (lw, lh) = ((w >> level).max(1), (h >> level).max(1));
                let device = context.device();
                assert_eq!(
                    read_mip(device, a, level, lw, lh),
                    read_mip(device, b, level, lw, lh),
                    "{w}x{h} mip {level}"
                );
            }
        }
    }

    /// An image whose mips the CPU filters, whatever the device could do.
    fn cpu_mip_image(context: &Arc<ZenGpuContext>, w: u32, h: u32, rgba: &[u8]) -> ZenGpuImage {
        use super::super::image::make_image_texture;
        let levels = mip_levels(w, h);
        let handle = make_image_texture(context, w, h, rgba, levels, Format::Rgba8Unorm, Mips::Cpu)
            .expect("texture");
        ZenGpuImage {
            context: Arc::clone(context),
            texture: GpuTexture::from_zengpu(handle, (w, h)),
            levels,
            mips: Mips::Cpu,
        }
    }

    /// Polls until the context has nothing left to upload.
    fn settle(context: &ZenGpuContext) {
        let started = Instant::now();
        while context.poll_uploads().expect("poll") > 0 {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "mips never landed"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    fn cpu_mips_are_filtered_off_the_calling_thread_and_match_the_chain() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let (w, h) = (300u32, 171u32);
        let rgba: Vec<u8> = (0..w * h * 4)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let image = cpu_mip_image(&context, w, h, &rgba);
        let texture = image.texture().zengpu();
        assert!(
            locked(&context.cpu_mips).contains_key(&texture),
            "the call returned with the filter still to run"
        );
        settle(&context);
        assert!(image.upload_complete().expect("complete"));
        let (mut lw, mut lh) = (w, h);
        for (level, want) in cpu_chain(w, h, &rgba, image.levels).iter().enumerate() {
            let level = u32::try_from(level).expect("level");
            assert_eq!(
                read_mip(context.device(), texture, level, lw, lh),
                *want,
                "mip {level}"
            );
            (lw, lh) = ((lw >> 1).max(1), (lh >> 1).max(1));
        }
    }

    #[test]
    fn finished_cpu_mips_wake_and_ask_for_a_frame_until_they_land() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let woken = Arc::new(AtomicUsize::new(0));
        let waker: FrameWaker = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, Ordering::SeqCst);
            })
        };
        context.wakers.add(&waker);
        let rgba = vec![90u8; 256 * 256 * 4];
        let _image = cpu_mip_image(&context, 256, 256, &rgba);
        let started = Instant::now();
        while !context.wants_frame() || woken.load(Ordering::SeqCst) == 0 {
            assert!(started.elapsed() < Duration::from_secs(20), "never done");
            thread::sleep(Duration::from_millis(1));
        }
        context.poll_uploads().expect("poll");
        assert!(!context.wants_frame(), "the frame queued the mips");
    }

    #[test]
    fn cpu_mips_of_a_destroyed_or_rewritten_image_do_not_land() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let solid = |v: u8| [v, 9, 77, 255].repeat(64 * 64);
        drop(cpu_mip_image(&context, 64, 64, &solid(1)));
        assert!(
            locked(&context.cpu_mips).is_empty(),
            "destroyed with its mips pending"
        );
        let mut image = cpu_mip_image(&context, 64, 64, &solid(2));
        for v in 3..10 {
            image
                .update(&Image::new((64, 64), solid(v)))
                .expect("update");
        }
        assert!(
            locked(&context.cpu_mips).len() <= 1,
            "one filter for the texture, or none when it is done"
        );
        settle(&context);
        for level in 0..image.levels {
            let side = (64u32 >> level).max(1);
            assert_eq!(
                read_mip(
                    context.device(),
                    image.texture().zengpu(),
                    level,
                    side,
                    side
                ),
                [9, 9, 77, 255].repeat((side * side) as usize),
                "mip {level}"
            );
        }
    }

    #[test]
    fn queued_mip_updates_are_ordered_and_keep_the_latest_pixels() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let mut image = context
            .upload_image(
                &Image::new((32, 16), vec![0; 32 * 16 * 4]),
                Sampling::Smooth,
            )
            .expect("image");
        for value in 0..40u8 {
            image
                .update(&Image::new((32, 16), [value, 23, 91, 255].repeat(32 * 16)))
                .expect("queued update");
        }
        for level in 0..image.levels {
            let (w, h) = ((32 >> level).max(1), (16 >> level).max(1));
            assert_eq!(
                read_mip(context.device(), image.texture().zengpu(), level, w, h),
                [39, 23, 91, 255].repeat(w as usize * h as usize)
            );
        }
        assert!(
            image
                .upload_complete()
                .expect("readback completed all earlier uploads")
        );
    }
}
