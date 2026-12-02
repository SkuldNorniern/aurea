//! Mip chains for images: built on the GPU when it can, else on the CPU.

use std::iter::once;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

use aurea_raster::image::downsample::area_downsample;
use zengpu::native::NativeDevice;
use zengpu::{
    Bindings, DispatchOp, GpuDevice, GpuError, PipelineHandle, Scalar, TextureHandle,
    TextureRegion, TextureWrite,
};

use super::context::{PendingMip, ZenGpuContext, locked, track_upload};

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
    let mut chain = Vec::with_capacity(levels.saturating_sub(1) as usize);
    let (mut w, mut h) = (width, height);
    for _ in 1..levels {
        let (dw, dh) = ((w >> 1).max(1), (h >> 1).max(1));
        let level = area_downsample(chain.last().map_or(rgba, Vec::as_slice), (w, h), (dw, dh))
            .map_err(|_| GpuError::Backend("CPU mip filtering failed".into()))?;
        chain.push(level);
        (w, h) = (dw, dh);
    }
    // filtering stays out of the lock, other threads poll through it.
    let mut jobs = locked(&context.mip_jobs);
    if device.capabilities().transfers.texture_region_write {
        let writes: Vec<TextureWrite<'_>> = once(rgba)
            .chain(chain.iter().map(Vec::as_slice))
            .zip(0u32..)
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
            .collect();
        let work = device.write_textures(&writes)?;
        track_upload(&mut jobs, texture, PendingMip::new(work));
        return Ok(());
    }
    device.upload_texture_data(texture, rgba)?;
    for (mip, level) in (1..).zip(&chain) {
        match device.upload_texture_data_region(texture, mip, 0, level) {
            Ok(()) => {}
            Err(GpuError::UnsupportedFeatures(_)) if mip == 1 => {
                return device.generate_mipmaps(texture);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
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
        Some(device.write_textures(&[TextureWrite {
            texture,
            region: TextureRegion::rect(0, 0, width, height),
            data: rgba,
            bytes_per_row: width * 4,
        }])?)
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
        .map(|(images, scalars, grid)| DispatchOp {
            pipeline,
            bindings: Bindings {
                images,
                scalars,
                ..Default::default()
            },
            grid: *grid,
        })
        .collect();
    let work = device.submit_batch(0, &ops)?;
    Ok(PendingMip {
        dependencies: upload.into_iter().collect(),
        ..PendingMip::new(work)
    })
}

pub(super) fn mip_levels(width: u32, height: u32) -> u32 {
    u32::BITS - width.max(height).max(1).leading_zeros()
}

#[cfg(test)]
mod tests {
    use super::super::image::ZenGpuImage;
    use super::*;
    use crate::types::{Image, Sampling};
    use aurea_raster::image::downsample::area_downsample;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use zengpu::{Format, TexDim, TextureDesc, TextureUsage};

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
    fn mip_chains_run_down_to_one_texel() {
        assert_eq!(mip_levels(1, 1), 1);
        assert_eq!(mip_levels(256, 1), 9);
        assert_eq!(mip_levels(4096, 300), 13);
        assert_eq!(mip_levels(4097, 1), 13);
        assert_eq!(mip_levels(0, 0), 1, "an empty image still has one");
    }

    #[test]
    fn smooth_images_carry_area_filtered_mips() {
        use zengpu::{BufferDesc, BufferUsage, MemoryUsage};
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let image = Image::new(3, 1, vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]);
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
        use zengpu::{BufferDesc, BufferUsage, MemoryUsage};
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
        let image = Image::new(width, height, rgba);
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
                    .upload_image(&Image::new(w, h, data), Sampling::Smooth)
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
    fn queued_mip_updates_are_ordered_and_keep_the_latest_pixels() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let mut image = context
            .upload_image(&Image::new(32, 16, vec![0; 32 * 16 * 4]), Sampling::Smooth)
            .expect("image");
        for value in 0..40u8 {
            image
                .update(&Image::new(32, 16, [value, 23, 91, 255].repeat(32 * 16)))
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

    #[test]
    fn a_mipmapped_image_uploads() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let device = context.device();
        let (w, h) = (64, 32);
        let texture = device
            .create_texture(TextureDesc {
                width: w,
                height: h,
                depth: 1,
                format: Format::Rgba8Unorm,
                usage: TextureUsage::SAMPLED
                    | TextureUsage::TRANSFER_DST
                    | TextureUsage::TRANSFER_SRC,
                samples: 1,
                dimension: TexDim::D2,
                mip_levels: mip_levels(w, h),
                array_layers: 1,
            })
            .expect("texture");
        device
            .upload_texture_data(texture, &vec![0x80u8; (w * h * 4) as usize])
            .expect("level 0");
        device.generate_mipmaps(texture).expect("mips");
        context.destroy_image(texture);
    }
}
