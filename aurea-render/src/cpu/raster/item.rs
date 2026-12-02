//! One display item: the command to the shape that draws it.

use crate::cpu::raster::effect;
use crate::cpu::raster::image::ImageScratch;
use crate::scene::command::DrawCommand;
use crate::scene::command::quad_bounds;
use crate::scene::display_list::DisplayItem;
use aurea_foundation::AureaResult;
use aurea_math::floor;
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::PaintStyle;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::circle;
use aurea_raster::raster::fill::{self, PathScratch};
use aurea_raster::raster::glyph;
use aurea_raster::raster::gradient;
use aurea_raster::raster::image;
use aurea_raster::raster::pixel;
use aurea_raster::raster::rect;
use aurea_raster::raster::round_rect;
use aurea_raster::raster::stroke;
use core::mem;

#[allow(clippy::too_many_arguments)]
pub(crate) fn render(
    item: &DisplayItem,
    buf: &mut Band<'_>,
    scratch_path: &mut PathScratch,
    scratch_row: &mut ImageScratch,
    bw: u32,
    clip: ClipBox,
) -> AureaResult<()> {
    if clip.is_empty() {
        return Ok(());
    }
    let alpha = item.opacity.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return Ok(());
    }
    match &item.command {
        DrawCommand::Backdrop(bounds, effects) => {
            // buf holds the whole frame, so every row an effect reads is in it
            let rows = u32::try_from(buf.len()).unwrap_or(u32::MAX) / bw.max(1);
            effect::backdrop(
                effects,
                *bounds,
                buf,
                (bw, rows),
                clip,
                &mut scratch_row.effect,
            );
        }
        DrawCommand::DrawColumns(x, wide, spans, color) => {
            let paint = Paint::new().color(pixel::fade_color(*color, alpha));
            // Start at the first column the clip reaches. Stop past its right edge.
            let first = floor((clip.left() - x) / wide).max(0.0);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            for (i, (top, bottom)) in spans.iter().enumerate().skip(first as usize) {
                let left = x + i as f32 * wide;
                if left >= clip.right() {
                    break;
                }
                let bar = Rect::new(left, *top, *wide, bottom - top);
                rect::draw(&bar, &paint, item.blend_mode, buf, bw, clip);
            }
        }
        DrawCommand::DrawRect(rect, paint) => {
            rect::draw(
                rect,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawRoundRect(rect, radius, paint) => {
            round_rect::draw(
                *rect,
                *radius,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawShadow(rect, radius, blur, color) => {
            round_rect::shadow(
                *rect,
                *radius,
                *blur,
                pixel::fade_color(*color, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawCircle(center, radius, paint) => {
            circle::draw(
                *center,
                *radius,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawPath(path, paint) => {
            draw_path(
                path,
                &pixel::fade_paint(paint, alpha),
                item.blend_mode,
                buf,
                scratch_path,
                bw,
                clip,
            )?;
        }
        DrawCommand::DrawGlyphMask(mask, origin, color) => {
            glyph::draw_blended(
                mask,
                *origin,
                pixel::fade_color(*color, alpha),
                item.blend_mode,
                buf,
                bw,
                clip,
            );
        }
        DrawCommand::DrawImageQuad(image, src, quad, sampling) => {
            image::draw_quad(
                image,
                *src,
                *quad,
                quad_bounds(quad),
                *sampling,
                item.blend_mode,
                alpha,
                buf,
                &mut scratch_row.draw,
                true,
                bw,
                clip,
            );
        }
        DrawCommand::DrawImageRect(image, dest, sampling) => {
            let src = Rect::new(0.0, 0.0, image.width as f32, image.height as f32);
            image::draw(
                image,
                src,
                *dest,
                *sampling,
                item.blend_mode,
                alpha,
                buf,
                &mut scratch_row.draw,
                bw,
                clip,
            );
        }
        DrawCommand::DrawImageRegion(image, src, dest, sampling) => {
            image::draw(
                image,
                *src,
                *dest,
                *sampling,
                item.blend_mode,
                alpha,
                buf,
                &mut scratch_row.draw,
                bw,
                clip,
            );
        }
        DrawCommand::FillLinearGradient(grad, rect) => {
            let faded;
            let grad = if alpha < 1.0 {
                faded = gradient::fade_linear(grad, alpha);
                &faded
            } else {
                grad
            };
            gradient::fill_linear(
                grad,
                *rect,
                item.blend_mode,
                buf,
                bw,
                clip,
                &mut scratch_row.ramp,
            );
        }
        DrawCommand::FillRadialGradient(grad, rect) => {
            let faded;
            let grad = if alpha < 1.0 {
                faded = gradient::fade_radial(grad, alpha);
                &faded
            } else {
                grad
            };
            gradient::fill_radial(grad, *rect, item.blend_mode, buf, bw, clip);
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_path(
    path: &Path,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    scratch_path: &mut PathScratch,
    bw: u32,
    clip: ClipBox,
) -> AureaResult<()> {
    if paint.style == PaintStyle::Stroke {
        let reused = mem::take(&mut scratch_path.outline);
        let outline = stroke::outline_path(
            path,
            &stroke::StrokeStyle::of(paint),
            reused,
            &mut scratch_path.stroke,
        );
        let drawn = fill_path(&outline, paint, mode, buf, scratch_path, bw, clip);
        scratch_path.outline = outline.commands;
        return drawn;
    }

    fill_path(path, paint, mode, buf, scratch_path, bw, clip)
}

fn fill_path(
    path: &Path,
    paint: &Paint,
    mode: BlendMode,
    buf: &mut Band<'_>,
    scratch_path: &mut PathScratch,
    bw: u32,
    clip: ClipBox,
) -> AureaResult<()> {
    fill::fill_path(path, paint.color, mode, buf, bw, clip, scratch_path);
    Ok(())
}
