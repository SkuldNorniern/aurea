//! Resolves a lowered [`RenderBatches`] into a [`FramePlan`].

use alloc::vec::Vec;
use core::time::Duration;

use crate::clock::Instant;
use aurea_foundation::{AureaError, AureaResult};

use crate::gpu::batch::{
    GradientInstance as BatchGradient, ImageDraw, ImageSource, RenderBatches, TextDraw,
};
use crate::types::Sampling;
use aurea_raster::numeric::f32_to_u32_clamped;

use crate::gpu::atlas::MaskAtlas;
use crate::gpu::backend::Gpu2dBackend;
use crate::gpu::frame_plan::{FramePlan, GradientPlanEntry, ImagePlanEntry, TextPlanEntry};
use crate::gpu::texture_cache::TextureCache;
use crate::gpu::yuv_cache::YuvCache;
use aurea_raster::geometry::point::Point;
use mantissa::hypot;

/// Where [`resolve_frame`]'s time went, read only when asked for.
#[derive(Clone, Copy, Default)]
pub struct ResolveTimes {
    /// Gradients and images, with their uploads.
    pub images: Duration,
    /// Text masks, with their atlas uploads.
    pub glyphs: Duration,
}

/// Fill `plan` from `batches`, resolving all texture slots through `cache`. With `timed`, the
/// times of its two parts come back.
pub fn resolve_frame<B: Gpu2dBackend>(
    batches: &RenderBatches,
    (cache, yuv): (&mut TextureCache, &mut YuvCache),
    atlas: &mut MaskAtlas,
    backend: &mut B,
    frame: u64,
    plan: &mut FramePlan,
    timed: bool,
) -> AureaResult<ResolveTimes> {
    let mut times = ResolveTimes::default();
    let started = timed.then(Instant::now);
    plan.reset();
    plan.clear = batches.clear;
    plan.order.extend_from_slice(&batches.order);
    plan.clips.extend_from_slice(&batches.clips);
    plan.path_clips.extend_from_slice(&batches.path_clips);
    plan.backdrops.extend_from_slice(&batches.backdrops);
    plan.blends.extend_from_slice(&batches.blends);

    // Pin the entire cached working set before the first upload. Otherwise a
    // cache above its soft limits evicts not-yet-resolved tiles from this frame.
    for g in &batches.gradients {
        cache.pin(&g.table, table_width(&g.table), 1, frame);
    }
    for draw in &batches.images {
        match &draw.source {
            ImageSource::Pixels(image) => {
                cache.pin(image.data.shared_bytes(), image.width, image.height, frame);
            }
            ImageSource::Yuv(image) => yuv.pin(image, frame),
            ImageSource::Texture(_) => {}
        }
    }

    resolve_gradients(
        &batches.gradients,
        cache,
        backend,
        frame,
        &mut plan.gradients,
    )?;
    upload_plain_images(&batches.images, cache, backend, frame)?;
    resolve_images(
        &batches.images,
        (cache, yuv),
        backend,
        frame,
        &mut plan.images,
    )?;
    if let Some(from) = started {
        times.images = from.elapsed();
    }
    let texts_from = timed.then(Instant::now);
    resolve_texts(
        &batches.texts,
        cache,
        atlas,
        backend,
        frame,
        &mut plan.texts,
    )?;
    if let Some(from) = texts_from {
        times.glyphs = from.elapsed();
    }

    Ok(times)
}

/// Colours in a gradient's table of RGBA bytes.
fn table_width(table: &[u8]) -> u32 {
    u32::try_from(table.len() / 4).unwrap_or(0)
}

fn resolve_gradients<B: Gpu2dBackend>(
    gradients: &[BatchGradient],
    cache: &mut TextureCache,
    backend: &mut B,
    frame: u64,
    out: &mut Vec<GradientPlanEntry>,
) -> AureaResult<()> {
    for g in gradients {
        let size = (table_width(&g.table), 1);
        let slot = cache.resolve(&g.table, size, false, backend, frame)?;
        out.push(GradientPlanEntry {
            rect: g.rect,
            across: g.across,
            down: g.down,
            args: g.args,
            slot,
            cover: g.cover,
        });
    }
    Ok(())
}

/// Uploads this frame's new plain pixel images in one batch, so `resolve_images` hits them.
/// Malformed images are skipped and fail in `resolve_images`.
fn upload_plain_images<B: Gpu2dBackend>(
    images: &[ImageDraw],
    cache: &mut TextureCache,
    backend: &mut B,
    frame: u64,
) -> AureaResult<()> {
    let pending: Vec<_> = images
        .iter()
        .filter_map(|draw| match &draw.source {
            ImageSource::Pixels(image) => {
                let (iw, ih) = draw.source.size();
                let expected = (iw as usize).saturating_mul(ih as usize).saturating_mul(4);
                let fresh = !cache.has(image.data.shared_bytes(), iw, ih);
                (iw > 0 && ih > 0 && image.data.len() == expected && fresh).then_some((
                    image.data.shared_bytes(),
                    (iw, ih),
                    draw.sampling == Sampling::Smooth,
                ))
            }
            ImageSource::Texture(_) | ImageSource::Yuv(_) => None,
        })
        .collect();
    cache.upload_pictures(&pending, backend, frame)
}

fn resolve_images<B: Gpu2dBackend>(
    images: &[ImageDraw],
    (cache, yuv): (&mut TextureCache, &mut YuvCache),
    backend: &mut B,
    frame: u64,
    out: &mut Vec<ImagePlanEntry>,
) -> AureaResult<()> {
    for draw in images {
        let (iw, ih) = draw.source.size();
        if iw == 0 || ih == 0 {
            out.push(ImagePlanEntry::default());
            continue;
        }
        let slot = match &draw.source {
            ImageSource::Pixels(image) => {
                let expected = (iw as usize).saturating_mul(ih as usize).saturating_mul(4);
                if image.data.len() != expected {
                    return Err(AureaError::RenderingFailed);
                }
                let smooth = draw.sampling == Sampling::Smooth;
                cache.resolve_picture(
                    image.data.shared_bytes(),
                    (iw, ih),
                    smooth,
                    backend,
                    frame,
                )?
            }
            ImageSource::Yuv(image) => yuv.resolve(image, backend, frame)?,
            ImageSource::Texture(texture) => match cache.bind_texture(*texture, backend) {
                Some(slot) => slot,
                None => {
                    out.push(ImagePlanEntry::default());
                    continue;
                }
            },
        };
        let (iwf, ihf) = (iw as f32, ih as f32);
        let filter = if let ImageSource::Yuv(_) = &draw.source {
            let (wide, high) = drawn_size(draw);
            [iwf / wide.max(1.0), ihf / high.max(1.0)]
        } else {
            let flag = |on: bool| f32::from(u8::from(on));
            [
                flag(draw.sampling == Sampling::Nearest),
                flag(draw.sampling == Sampling::Smooth && shrinks(draw)),
            ]
        };
        let (rect, affine) = if let Some(q) = draw.quad {
            (
                [q[0].x, q[0].y, q[1].x - q[0].x, q[2].y - q[0].y],
                [q[1].y - q[0].y, q[2].x - q[0].x, 0.0, 0.0],
            )
        } else {
            (
                [draw.dest.x, draw.dest.y, draw.dest.width, draw.dest.height],
                [0.0; 4],
            )
        };
        out.push(ImagePlanEntry {
            rect,
            affine,
            uv: [
                draw.src.x / iwf,
                draw.src.y / ihf,
                (draw.src.x + draw.src.width) / iwf,
                (draw.src.y + draw.src.height) / ihf,
            ],
            tint: [
                f32::from(draw.tint.r) / 255.0,
                f32::from(draw.tint.g) / 255.0,
                f32::from(draw.tint.b) / 255.0,
                f32::from(draw.tint.a) / 255.0,
            ],
            sampling: [iwf, ihf, filter[0], filter[1]],
            slot,
        });
    }
    Ok(())
}

/// Whether `draw` packs more than one source texel into a pixel along either edge: a smooth
/// draw reads the mips then, and filters as linear when enlarging, as the CPU.
fn shrinks(draw: &ImageDraw) -> bool {
    let (wide, high) = drawn_size(draw);
    draw.src.width.abs() > wide || draw.src.height.abs() > high
}

/// How long the top and left edges of `draw` are on screen, in pixels.
fn drawn_size(draw: &ImageDraw) -> (f32, f32) {
    match draw.quad {
        Some([origin, right, bottom]) => {
            let length = |to: Point| hypot(to.x - origin.x, to.y - origin.y);
            (length(right), length(bottom))
        }
        None => (draw.dest.width.abs(), draw.dest.height.abs()),
    }
}

/// Uploads this frame's new text and path masks in one batch, so `resolve_texts` hits them.
fn upload_text_masks<'a, B: Gpu2dBackend>(
    texts: impl Iterator<Item = &'a TextDraw>,
    cache: &mut TextureCache,
    backend: &mut B,
    frame: u64,
) -> AureaResult<()> {
    let pending: Vec<_> = texts
        .filter_map(|text| {
            let (w, h) = mask_size(text);
            let pixels = (w as usize).saturating_mul(h as usize);
            let sized = text.mask.len() == pixels || text.mask.len() == pixels.saturating_mul(4);
            (w > 0 && h > 0 && sized && !cache.has(&text.mask, w, h)).then_some((
                &text.mask,
                (w, h),
                false,
            ))
        })
        .collect();
    cache.upload_plain(&pending, backend, frame)
}

fn resolve_texts<B: Gpu2dBackend>(
    texts: &[TextDraw],
    cache: &mut TextureCache,
    atlas: &mut MaskAtlas,
    backend: &mut B,
    frame: u64,
    out: &mut Vec<TextPlanEntry>,
) -> AureaResult<()> {
    // small masks go on atlas pages; the rest, and all of them on a backend without pages, get
    // textures of their own, uploaded together
    atlas.prune();
    let start = out.len();
    let mut own = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        let (w, h) = mask_size(text);
        let mono = text.mask.len() == w as usize * h as usize;
        let placed = if w == 0 || h == 0 {
            None
        } else {
            atlas.place(&text.mask, (w, h), mono, backend, frame)?
        };
        if placed.is_none() && w > 0 && h > 0 {
            own.push(i);
        }
        out.push(TextPlanEntry {
            rect: [text.rect.x, text.rect.y, text.rect.width, text.rect.height],
            color: [
                f32::from(text.color.r) / 255.0,
                f32::from(text.color.g) / 255.0,
                f32::from(text.color.b) / 255.0,
                f32::from(text.color.a) / 255.0,
            ],
            slot: placed.map_or(0, |p| p.slot),
            uv: placed.map_or([0.0, 0.0, 1.0, 1.0], |p| p.uv),
            mono,
        });
    }
    atlas.flush(backend)?;
    if own.is_empty() {
        return Ok(());
    }
    upload_text_masks(own.iter().map(|&i| &texts[i]), cache, backend, frame)?;
    for i in own {
        let text = &texts[i];
        out[start + i].slot = cache.resolve(&text.mask, mask_size(text), false, backend, frame)?;
    }
    Ok(())
}

/// A text draw's mask size, as its rect gives it.
fn mask_size(text: &TextDraw) -> (u32, u32) {
    (
        f32_to_u32_clamped(text.rect.width),
        f32_to_u32_clamped(text.rect.height),
    )
}
