//! The soft shadow of any path: its coverage at device scale, blurred, tinted, and drawn as an
//! image. The image is kept by `sampled`, so a repeat frame gets the same image back and its
//! display item keeps its key.

use super::geom::intersect_rects;
use super::key::hash_path;
use super::{MAX_SAMPLED, RecordingContext, sampled};
use crate::drawing::offset_path;
use crate::renderer::DrawingContext;
use crate::scene::command::DrawCommand;
use crate::scene::hit_test::path_bounds;
use crate::types::Sampling;
use alloc::vec;
use alloc::vec::Vec;
use aurea_foundation::{AureaResult, FastHasher};
use aurea_math::{ceil, floor, round, sqrt};
use aurea_raster::clip::ClipBox;
use aurea_raster::geometry::path::{Path, PathCommand};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::image::Image;
use aurea_raster::numeric::{f32_to_u8_clamped, f32_to_u32_clamped, f32_to_usize_clamped};
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::Paint;
use aurea_raster::paint::color::Color;
use aurea_raster::raster::band::Band;
use aurea_raster::raster::fill::{PathScratch, fill_path};
use core::hash::Hash;
use core::mem::swap;

/// Under this sigma, in device pixels, the blur is not worth a pass: the edge is hard.
const MIN_SIGMA: f32 = 0.3;
/// Box passes that stand in for the Gaussian.
const PASSES: usize = 3;

impl RecordingContext<'_> {
    /// Records the shadow of `path` moved by `offset`, blurred by sigma `blur` logical pixels.
    pub(super) fn shadow_path(
        &mut self,
        path: &Path,
        offset: Point,
        blur: f32,
        color: Color,
    ) -> AureaResult<()> {
        let sigma = self.s(blur.max(0.0));
        if sigma < MIN_SIGMA || !sigma.is_finite() {
            return self.draw_path(&offset_path(path, offset), &Paint::new().color(color));
        }
        let moved = offset_path(path, offset);
        let mut commands = Vec::with_capacity(moved.commands.len());
        for command in &moved.commands {
            commands.push(self.s_command(command));
        }
        let physical = Path {
            commands,
            fill_rule: moved.fill_rule,
        };
        let bounds = path_bounds(&physical);
        let reach = ceil(sigma * 3.0) + 1.0;
        // where the shadow can show: the clip and the surface, and what blurs into them
        let mut visible = Rect::new(
            f32::MIN / 4.0,
            f32::MIN / 4.0,
            f32::MAX / 2.0,
            f32::MAX / 2.0,
        );
        if let Some(clip) = self.state.clip_rect {
            visible = intersect_rects(visible, clip);
        }
        if self.width > 0 && self.height > 0 {
            let surface = Rect::new(
                0.0,
                0.0,
                self.width as f32 * self.scale_factor,
                self.height as f32 * self.scale_factor,
            );
            visible = intersect_rects(visible, surface);
        }
        let outset = |r: Rect, by: f32| {
            Rect::new(r.x - by, r.y - by, r.width + 2.0 * by, r.height + 2.0 * by)
        };
        let wanted = intersect_rects(outset(bounds, reach), outset(visible, reach));
        if !(wanted.width > 0.0 && wanted.height > 0.0) {
            return Ok(());
        }
        let (x0, y0) = (floor(wanted.x), floor(wanted.y));
        let area = Rect::new(
            x0,
            y0,
            ceil(wanted.x + wanted.width) - x0,
            ceil(wanted.y + wanted.height) - y0,
        );
        if area.width * area.height > MAX_SAMPLED {
            return Ok(());
        }
        let local = moved_to_origin(&physical, area);
        // the shape within its area and not where that is: a card that scrolls keeps its shadow
        let mut what = FastHasher::default();
        "shadow_path".hash(&mut what);
        hash_path(&local, &mut what);
        for v in [area.width, area.height, sigma] {
            v.to_bits().hash(&mut what);
        }
        color.hash(&mut what);
        let key = what.finish_mixed();
        if let Some(image) = sampled::get(key) {
            self.add_command(DrawCommand::DrawImageRect(image, area, Sampling::Nearest));
            return Ok(());
        }
        let image = bake(&local, area, sigma, color);
        sampled::put(key, &image);
        self.add_command(DrawCommand::DrawImageRect(image, area, Sampling::Nearest));
        Ok(())
    }
}

/// `physical` in the pixels of `area`, to 1/256 of one, so the same shape comes out the same
/// wherever it is.
fn moved_to_origin(physical: &Path, area: Rect) -> Path {
    // adding zero turns -0.0 to 0.0, which hashes apart
    let snap = |v: f32| round(v * 256.0) / 256.0 + 0.0;
    let at = |p: Point| Point::new(snap(p.x - area.x), snap(p.y - area.y));
    Path {
        commands: physical
            .commands
            .iter()
            .map(|command| match *command {
                PathCommand::MoveTo(p) => PathCommand::MoveTo(at(p)),
                PathCommand::LineTo(p) => PathCommand::LineTo(at(p)),
                PathCommand::QuadTo(c, p) => PathCommand::QuadTo(at(c), at(p)),
                PathCommand::CubicTo(a, b, p) => PathCommand::CubicTo(at(a), at(b), at(p)),
                PathCommand::Close => PathCommand::Close,
            })
            .collect(),
        fill_rule: physical.fill_rule,
    }
}

/// The blurred, tinted image of `local`, a path in the pixels of the whole-pixel `area`.
fn bake(local: &Path, area: Rect, sigma: f32, color: Color) -> Image {
    let (w, h) = (
        f32_to_u32_clamped(area.width),
        f32_to_u32_clamped(area.height),
    );
    let mut pixels = vec![0u32; w as usize * h as usize];
    fill_path(
        local,
        Color::rgb(255, 255, 255),
        BlendMode::Normal,
        &mut Band::whole(&mut pixels),
        w,
        ClipBox::surface(w, h),
        &mut PathScratch::default(),
    );
    let mut plane: Vec<f32> = pixels.iter().map(|p| (p >> 24) as f32).collect();
    drop(pixels);
    blur_plane(&mut plane, w as usize, h as usize, sigma);
    let alpha = f32::from(color.a) / 255.0;
    let mut data = Vec::with_capacity(plane.len() * 4);
    for v in plane {
        let a = f32_to_u8_clamped(round(v * alpha));
        data.extend_from_slice(&[color.r, color.g, color.b, a]);
    }
    Image::new(w, h, data)
}

/// The box radii whose three passes come closest to a Gaussian of `sigma`.
fn box_radii(sigma: f32) -> [usize; PASSES] {
    let n = PASSES as f32;
    let ideal = sqrt(12.0 * sigma * sigma / n + 1.0);
    let mut lower = f32_to_usize_clamped(floor(ideal));
    if lower.is_multiple_of(2) {
        lower = lower.saturating_sub(1);
    }
    let lower = lower.max(1);
    let l = lower as f32;
    let wide = round((12.0 * sigma * sigma - n * l * l - 4.0 * n * l - 3.0 * n) / (-4.0 * l - 4.0));
    let wide = f32_to_usize_clamped(wide.max(0.0));
    let mut radii = [0; PASSES];
    for (i, r) in radii.iter_mut().enumerate() {
        let size = if i < wide { lower } else { lower + 2 };
        *r = (size - 1) / 2;
    }
    radii
}

/// Blurs the `w` by `h` plane by about a Gaussian of `sigma`: three box passes each way, with
/// zero beyond the edges.
fn blur_plane(plane: &mut Vec<f32>, w: usize, h: usize, sigma: f32) {
    let radii = box_radii(sigma);
    let mut other = vec![0.0f32; plane.len()];
    for r in radii {
        across(plane, &mut other, w, h, r);
        swap(plane, &mut other);
    }
    let mut sums = vec![0.0f32; w];
    for r in radii {
        down(plane, &mut other, &mut sums, w, h, r);
        swap(plane, &mut other);
    }
}

/// One horizontal box pass of radius `r` from `src` into `dst`.
fn across(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let scale = 1.0 / (2 * r + 1) as f32;
    for y in 0..h {
        let (from, to) = (&src[y * w..(y + 1) * w], &mut dst[y * w..(y + 1) * w]);
        let mut sum: f32 = from[..(r + 1).min(w)].iter().sum();
        for x in 0..w {
            to[x] = sum * scale;
            if x + r + 1 < w {
                sum += from[x + r + 1];
            }
            if x >= r {
                sum -= from[x - r];
            }
        }
    }
}

/// One vertical box pass of radius `r` from `src` into `dst`; `sums` is a row of scratch.
fn down(src: &[f32], dst: &mut [f32], sums: &mut [f32], w: usize, h: usize, r: usize) {
    let scale = 1.0 / (2 * r + 1) as f32;
    sums.fill(0.0);
    for row in src.chunks_exact(w).take((r + 1).min(h)) {
        for (s, v) in sums.iter_mut().zip(row) {
            *s += v;
        }
    }
    for y in 0..h {
        for (d, s) in dst[y * w..(y + 1) * w].iter_mut().zip(sums.iter()) {
            *d = s * scale;
        }
        if y + r + 1 < h {
            let add = &src[(y + r + 1) * w..(y + r + 2) * w];
            for (s, v) in sums.iter_mut().zip(add) {
                *s += v;
            }
        }
        if y >= r {
            let sub = &src[(y - r) * w..(y - r + 1) * w];
            for (s, v) in sums.iter_mut().zip(sub) {
                *s -= v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_moved_by_whole_pixels_is_the_same_in_its_area() {
        let at = |x: f32, y: f32| {
            let path = Path {
                commands: vec![
                    PathCommand::MoveTo(Point::new(x + 10.3, y + 4.1)),
                    PathCommand::LineTo(Point::new(x + 90.7, y + 60.2)),
                    PathCommand::LineTo(Point::new(x + 12.9, y + 71.6)),
                    PathCommand::Close,
                ],
                ..Path::default()
            };
            let mut h = FastHasher::default();
            hash_path(
                &moved_to_origin(&path, Rect::new(x, y, 100.0, 80.0)),
                &mut h,
            );
            h.finish_mixed()
        };
        assert_eq!(at(0.0, 0.0), at(700.0, 1300.0));
    }

    #[test]
    fn box_radii_grow_with_sigma() {
        let (small, big) = (box_radii(2.0), box_radii(20.0));
        assert!(big.iter().sum::<usize>() > small.iter().sum::<usize>());
        assert!(small.iter().all(|&r| r >= 1));
    }

    #[test]
    fn blur_keeps_the_sum_of_a_plane_away_from_the_edges() {
        let (w, h) = (64, 64);
        let mut plane = vec![0.0f32; w * h];
        for y in 28..36 {
            for x in 28..36 {
                plane[y * w + x] = 255.0;
            }
        }
        let before: f32 = plane.iter().sum();
        blur_plane(&mut plane, w, h, 3.0);
        let after: f32 = plane.iter().sum();
        assert!((after - before).abs() < before * 0.001, "{before} {after}");
        assert!(plane[32 * w + 32] < 255.0);
    }
}
