//! Reading an image between its pixels: bilinear for enlarging, a box average for shrinking.

use crate::image::Image;
use crate::math::{ceil, floor};
use crate::numeric::f32_to_i32_clamped;
use crate::numeric::f32_to_u32_clamped;
use crate::numeric::f32_to_usize_clamped;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Premultiplied copy of one image, kept while the image stays the same. Only for images up to
/// 256 by 256 pixels, and only when a draw reads at least two texels per pixel on average.
#[derive(Debug, Default)]
pub struct PremulCache {
    source: Option<Image>,
    pixels: Vec<[f32; 4]>,
}

impl PremulCache {
    /// The premultiplied pixels of `image`, when `estimated_reads` reads make them worth keeping.
    /// `None` means the image is read directly.
    pub fn prepare(&mut self, image: &Image, estimated_reads: usize) -> Option<&[[f32; 4]]> {
        let count = (image.width as usize).checked_mul(image.height as usize)?;
        if count == 0
            || count > 256 * 256
            || image.data.len() != count * 4
            || estimated_reads < count.saturating_mul(2)
        {
            return None;
        }
        let same = self.source.as_ref().is_some_and(|old| {
            old.width == image.width
                && old.height == image.height
                && Arc::ptr_eq(&old.data, &image.data)
        });
        if !same {
            self.source = None;
            self.pixels.clear();
            self.pixels.try_reserve_exact(count).ok()?;
            self.pixels
                .extend(image.data.as_chunks::<4>().0.iter().take(count).map(|px| {
                    let a = f32::from(px[3]) / 255.0;
                    [
                        f32::from(px[0]) * a,
                        f32::from(px[1]) * a,
                        f32::from(px[2]) * a,
                        f32::from(px[3]),
                    ]
                }));
            self.source = Some(image.clone());
        }
        Some(&self.pixels)
    }
}

/// The source pixels a draw may read: its source rect, clamped to the image. All four are
/// inclusive pixel indices.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// First column.
    pub x0: i32,
    /// First row.
    pub y0: i32,
    /// Last column.
    pub x1: i32,
    /// Last row.
    pub y1: i32,
}

fn premul(image: &Image, x: i32, y: i32) -> [f32; 4] {
    let (x, y) = (x.unsigned_abs() as usize, y.unsigned_abs() as usize);
    let i = (y * image.width as usize + x) * 4;
    let Some(px) = image.data.get(i..i + 4) else {
        return [0.0; 4];
    };
    let a = f32::from(px[3]) / 255.0;
    [
        f32::from(px[0]) * a,
        f32::from(px[1]) * a,
        f32::from(px[2]) * a,
        f32::from(px[3]),
    ]
}

fn pack(c: [f32; 4], alpha: f32) -> u32 {
    let a = c[3] * alpha;
    if a <= 0.0 {
        return 0;
    }
    let un = 255.0 / c[3];
    let byte = |v: f32| f32_to_u32_clamped((v + 0.5).clamp(0.0, 255.0));
    (byte(a) << 24) | (byte(c[0] * un) << 16) | (byte(c[1] * un) << 8) | byte(c[2] * un)
}

/// [`pack`] for an average of many texels, which skips its divide when they were all opaque.
#[inline]
fn pack_average(c: [f32; 4], alpha: f32) -> u32 {
    if alpha < 1.0 || c[3] < 254.99 {
        return pack(c, alpha);
    }
    let byte = |v: f32| f32_to_u32_clamped((v + 0.5).min(255.0));
    0xFF00_0000 | (byte(c[0]) << 16) | (byte(c[1]) << 8) | byte(c[2])
}

/// The texel nearest to `(u, v)`, clamped to the bounds `b`, packed as `0xAARRGGBB`. `alpha` is
/// a `0..=1` factor on the result.
pub fn nearest(image: &Image, b: Bounds, u: f32, v: f32, alpha: f32) -> u32 {
    if b.x0 > b.x1 || b.y0 > b.y1 {
        return 0;
    }
    pack(
        premul(
            image,
            f32_to_i32_clamped(floor(u)).clamp(b.x0, b.x1),
            f32_to_i32_clamped(floor(v)).clamp(b.y0, b.y1),
        ),
        alpha,
    )
}

/// The two pixels a bilinear read blends along one axis, and how far toward the second it sits.
#[derive(Clone, Copy, Debug)]
pub struct Taps {
    lo: i32,
    hi: i32,
    #[cfg(test)]
    t: f32,
    /// `t` in 256ths, for the integer read of opaque pixels.
    w: u32,
    /// `t` in 65536ths, for the integer read of translucent pixels: 256ths would move a
    /// low-alpha texel's colour by up to ~127 next to a high-alpha one.
    w16: u32,
}

impl Taps {
    /// The taps at pixel coordinate `u`, clamped to `lo..=hi`.
    pub fn at(u: f32, lo: i32, hi: i32) -> Self {
        let u = u - 0.5;
        let f = floor(u);
        let x = f32_to_i32_clamped(f);
        Self {
            lo: x.clamp(lo, hi),
            hi: (x + 1).clamp(lo, hi),
            #[cfg(test)]
            t: u - f,
            w: f32_to_u32_clamped(((u - f) * 256.0 + 0.5).min(256.0)),
            w16: f32_to_u32_clamped(((u - f) * 65536.0 + 0.5).min(65536.0)),
        }
    }
}

/// Bilinear sample at image position `(u, v)`, pixel centres at `n + 0.5`.
#[cfg(test)]
pub fn bilinear(image: &Image, b: Bounds, u: f32, v: f32, alpha: f32) -> u32 {
    if b.x0 > b.x1 || b.y0 > b.y1 {
        return 0;
    }
    bilinear_taps(
        image,
        Taps::at(u, b.x0, b.x1),
        Taps::at(v, b.y0, b.y1),
        alpha,
    )
}

/// [`bilinear`] with its taps worked out, the float read the integer ones stay within 1 of.
#[cfg(test)]
pub fn bilinear_taps(image: &Image, x: Taps, y: Taps, alpha: f32) -> u32 {
    bilinear_with(x, y, alpha, |x, y| premul(image, x, y))
}

#[cfg(test)]
fn bilinear_with(x: Taps, y: Taps, alpha: f32, mut read: impl FnMut(i32, i32) -> [f32; 4]) -> u32 {
    let p00 = read(x.lo, y.lo);
    let p10 = read(x.hi, y.lo);
    let p01 = read(x.lo, y.hi);
    let p11 = read(x.hi, y.hi);
    let mut out = [0.0; 4];
    for (k, o) in out.iter_mut().enumerate() {
        let top = p00[k] + (p10[k] - p00[k]) * x.t;
        let bottom = p01[k] + (p11[k] - p01[k]) * x.t;
        *o = top + (bottom - top) * y.t;
    }
    pack(out, alpha)
}

/// [`bilinear_taps`] in integers, for texels of any alpha. Each colour is premultiplied exactly
/// (`c * a`) and weighted at 16 bits per tap; the sums are divided back out by the summed alpha,
/// so nothing is rounded before the last step. `af` is the draw's alpha in 256ths.
fn blend_translucent(texels: [u32; 4], x: Taps, y: Taps, af: u32) -> u32 {
    let (x1, y1) = (u64::from(x.w16), u64::from(y.w16));
    let (x0, y0) = (65536 - x1, 65536 - y1);
    let weights = [x0 * y0, x1 * y0, x0 * y1, x1 * y1];
    let (mut colour, mut alpha) = ([0u64; 3], 0u64);
    for (p, w) in texels.into_iter().zip(weights) {
        let a = u64::from(p >> 24);
        alpha += w * a;
        for (k, c) in colour.iter_mut().enumerate() {
            *c += w * a * u64::from((p >> (8 * k)) & 0xFF);
        }
    }
    if alpha == 0 {
        return 0;
    }
    // `alpha` is the blended alpha in 2^32 x (0..=255); scale by the draw's alpha in 2^8.
    let out_alpha = (alpha * u64::from(af) + (1 << 39)) >> 40;
    if out_alpha == 0 {
        return 0;
    }
    let half = alpha / 2;
    let channel = |k: usize| u8::try_from(((colour[k] + half) / alpha).min(255)).unwrap_or(u8::MAX);
    let a = u8::try_from(out_alpha).unwrap_or(u8::MAX);
    (u32::from(a) << 24)
        | (u32::from(channel(0)) << 16)
        | (u32::from(channel(1)) << 8)
        | u32::from(channel(2))
}

/// Bilinear sample at `(u, v)` in integers, for one read. Each channel is within 1 of the float
/// read.
pub fn bilinear_fast(image: &Image, b: Bounds, u: f32, v: f32, alpha: f32) -> u32 {
    if b.x0 > b.x1 || b.y0 > b.y1 {
        return 0;
    }
    let stride = image.width as usize * 4;
    let (x, y) = (Taps::at(u, b.x0, b.x1), Taps::at(v, b.y0, b.y1));
    let row = |at: i32| {
        let start = at.unsigned_abs() as usize * stride;
        image.data.get(start..start + stride)
    };
    let (Some(top), Some(bottom)) = (row(y.lo), row(y.hi)) else {
        return 0;
    };
    let af = f32_to_u32_clamped((alpha * 256.0 + 0.5).min(256.0));
    between_rows(top, bottom, x, y, alpha, af)
}

/// The read at taps `x` and `y` of the two rows `y` names. Opaque texels at full alpha blend two
/// channels per integer multiply; all others go through [`blend_translucent`].
#[inline(always)]
fn between_rows(top: &[u8], bottom: &[u8], x: Taps, y: Taps, alpha: f32, af: u32) -> u32 {
    let texel = |row: &[u8], at: i32| {
        let i = at.unsigned_abs() as usize * 4;
        row.get(i..i + 4)
            .map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
    };
    let (Some(p00), Some(p10), Some(p01), Some(p11)) = (
        texel(top, x.lo),
        texel(top, x.hi),
        texel(bottom, x.lo),
        texel(bottom, x.hi),
    ) else {
        return 0;
    };
    // four clear texels read as nothing; most of a text image is
    if (p00 | p10 | p01 | p11) >> 24 == 0 {
        return 0;
    }
    if alpha < 1.0 || p00 & p10 & p01 & p11 < 0xFF00_0000 {
        return blend_translucent([p00, p10, p01, p11], x, y, af);
    }
    // Bytes are r, g, b, a: red and blue share one word, green the other.
    let lerp = |a: u32, b: u32, t: u32| ((a * (256 - t) + b * t + 0x0080_0080) >> 8) & 0x00FF_00FF;
    let pair = |shift: u32| {
        let m = |p: u32| (p >> shift) & 0x00FF_00FF;
        lerp(lerp(m(p00), m(p10), x.w), lerp(m(p01), m(p11), x.w), y.w)
    };
    let (rb, g) = (pair(0), pair(8) & 0xFF);
    0xFF00_0000 | ((rb & 0xFF) << 16) | (g << 8) | (rb >> 16)
}

/// One row of `bilinear_taps` reads into `out`, one per column; returns whether all came out
/// opaque. Opaque texels at full alpha blend two channels per integer multiply; all others go
/// through `blend_translucent`. Both stay within 1 of the float read.
pub fn bilinear_row(image: &Image, columns: &[Taps], y: Taps, alpha: f32, out: &mut [u32]) -> bool {
    let stride = image.width as usize * 4;
    let row = |at: i32| {
        let start = at.unsigned_abs() as usize * stride;
        image.data.get(start..start + stride)
    };
    let (Some(top), Some(bottom)) = (row(y.lo), row(y.hi)) else {
        out.fill(0);
        return false;
    };
    let af = f32_to_u32_clamped((alpha * 256.0 + 0.5).min(256.0));
    let mut all_opaque = true;
    for (o, x) in out.iter_mut().zip(columns) {
        *o = between_rows(top, bottom, *x, y, alpha, af);
        all_opaque &= *o >> 24 == 255;
    }
    all_opaque
}

/// The pixels `[u0, u1)` covers along one axis, clamped to `lo..=hi`, each with the length of it
/// covered, as `area` weighs them. A span wholly past an end reads the pixel at that end.
pub fn area_weights(
    u0: f32,
    u1: f32,
    lo: i32,
    hi: i32,
) -> impl Iterator<Item = (i32, f32)> + Clone {
    let (first, end) = (lo as f32, hi as f32 + 1.0);
    let (u0, u1) = if u1 <= first {
        (first, first + 1.0)
    } else if u0 >= end {
        (end - 1.0, end)
    } else {
        (u0, u1)
    };
    let xs = f32_to_i32_clamped(floor(u0)).max(lo)..=(f32_to_i32_clamped(ceil(u1)) - 1).min(hi);
    xs.map(move |x| (x, ((x + 1) as f32).min(u1) - (x as f32).max(u0)))
}

/// The area-weighted average of the image over `[u0, u1) x [v0, v1)`, packed as `0xAARRGGBB`.
/// `alpha` is a `0..=1` factor on the result.
pub fn area(
    image: &Image,
    b: Bounds,
    (u0, v0): (f32, f32),
    (u1, v1): (f32, f32),
    alpha: f32,
) -> u32 {
    area_with(
        area_weights(u0, u1, b.x0, b.x1),
        area_weights(v0, v1, b.y0, b.y1),
        alpha,
        |x, y| premul(image, x, y),
    )
}

/// [`area`] for a whole draw, row by row. A source row is averaged across once and kept while the
/// next output rows still read it, so the cost follows source rows, not their reads per pixel.
#[derive(Debug, Default)]
pub struct Shrink {
    /// Each output column's source columns, from `starts[i]` to `starts[i + 1]`.
    columns: Vec<(i32, f32)>,
    starts: Vec<usize>,
    /// Each output column's summed weight.
    widths: Vec<f32>,
    /// The source columns any output column reads.
    span: (i32, i32),
    rows: Vec<(i32, f32)>,
    texels: Vec<[f32; 4]>,
    /// Kept source rows, each one output row long, and which row each holds.
    kept: Vec<[f32; 4]>,
    held: Vec<Option<i32>>,
    sums: Vec<[f32; 4]>,
}

impl Shrink {
    /// Readies a draw of output columns reading `[u, u + step)` each, of rows `step_y` tall.
    pub fn start(&mut self, us: impl Iterator<Item = f32>, step: f32, step_y: f32, b: Bounds) {
        self.columns.clear();
        self.starts.clear();
        self.widths.clear();
        for u in us {
            self.starts.push(self.columns.len());
            let before = self.columns.len();
            self.columns
                .extend(area_weights(u, u + step, b.x0, b.x1).filter(|(_, weight)| *weight > 0.0));
            self.widths
                .push(self.columns[before..].iter().map(|(_, w)| w).sum());
        }
        self.starts.push(self.columns.len());
        self.span = self
            .columns
            .iter()
            .fold((i32::MAX, i32::MIN), |(lo, hi), (x, _)| {
                (lo.min(*x), hi.max(*x))
            });
        // no row outside the bounds is read
        let rows = b.y1.abs_diff(b.y0) as usize + 1;
        let slots = f32_to_usize_clamped(ceil(step_y))
            .saturating_add(2)
            .min(rows);
        self.kept.clear();
        self.kept.resize(self.widths.len() * slots, [0.0; 4]);
        self.held.clear();
        self.held.resize(slots, None);
        self.sums.clear();
        self.sums.resize(self.widths.len(), [0.0; 4]);
    }

    /// Averages source row `y` across into its slot, unless it is already there.
    fn across(&mut self, image: &Image, y: i32) -> usize {
        let slots = self.held.len();
        let slot = y.unsigned_abs() as usize % slots;
        let width = self.widths.len();
        if self.held[slot] == Some(y) {
            return slot;
        }
        self.held[slot] = Some(y);
        let (from, to) = self.span;
        self.texels.clear();
        if from <= to {
            let stride = image.width as usize * 4;
            let row = y.unsigned_abs() as usize * stride;
            let (lo, hi) = (from.unsigned_abs() as usize, to.unsigned_abs() as usize);
            let bytes = image
                .data
                .get(row + lo * 4..row + (hi + 1) * 4)
                .unwrap_or(&[]);
            self.texels
                .extend(bytes.as_chunks::<4>().0.iter().map(|px| {
                    let a = f32::from(px[3]) / 255.0;
                    [
                        f32::from(px[0]) * a,
                        f32::from(px[1]) * a,
                        f32::from(px[2]) * a,
                        f32::from(px[3]),
                    ]
                }));
        }
        let out = &mut self.kept[slot * width..(slot + 1) * width];
        for (i, o) in out.iter_mut().enumerate() {
            let mut sum = [0.0_f32; 4];
            for &(x, weight) in &self.columns[self.starts[i]..self.starts[i + 1]] {
                let at = (x - from).unsigned_abs() as usize;
                let texel = self.texels.get(at).copied().unwrap_or([0.0; 4]);
                for k in 0..4 {
                    sum[k] += texel[k] * weight;
                }
            }
            *o = sum;
        }
        slot
    }

    /// One output row reading `[v, v + step_y)` into `out`, one per column; returns whether all
    /// came out opaque.
    pub fn row(
        &mut self,
        image: &Image,
        (v, step_y): (f32, f32),
        b: Bounds,
        alpha: f32,
        out: &mut [u32],
    ) -> bool {
        self.rows.clear();
        self.rows
            .extend(area_weights(v, v + step_y, b.y0, b.y1).filter(|(_, weight)| *weight > 0.0));
        self.sums.fill([0.0; 4]);
        let width = self.widths.len();
        let mut tall = 0.0;
        for i in 0..self.rows.len() {
            let (y, weight) = self.rows[i];
            tall += weight;
            let slot = self.across(image, y);
            let held = &self.kept[slot * width..(slot + 1) * width];
            for (sum, across) in self.sums.iter_mut().zip(held) {
                for k in 0..4 {
                    sum[k] += across[k] * weight;
                }
            }
        }
        let mut all_opaque = true;
        for (o, (sum, wide)) in out.iter_mut().zip(self.sums.iter().zip(&self.widths)) {
            let total = tall * wide;
            *o = if total > 0.0 {
                pack_average(sum.map(|s| s / total), alpha)
            } else {
                0
            };
            all_opaque &= *o >> 24 == 255;
        }
        all_opaque
    }
}

/// [`area`] over premultiplied pixels from [`PremulCache::prepare`], `width` pixels to a row.
pub fn area_prepared(
    pixels: &[[f32; 4]],
    width: u32,
    b: Bounds,
    lo: (f32, f32),
    hi: (f32, f32),
    alpha: f32,
) -> u32 {
    area_with(
        area_weights(lo.0, hi.0, b.x0, b.x1),
        area_weights(lo.1, hi.1, b.y0, b.y1),
        alpha,
        |x, y| {
            pixels
                .get(y.unsigned_abs() as usize * width as usize + x.unsigned_abs() as usize)
                .copied()
                .unwrap_or([0.0; 4])
        },
    )
}

fn area_with(
    xs: impl Iterator<Item = (i32, f32)> + Clone,
    ys: impl Iterator<Item = (i32, f32)>,
    alpha: f32,
    mut read: impl FnMut(i32, i32) -> [f32; 4],
) -> u32 {
    let mut sum = [0.0f32; 4];
    let mut total = 0.0;
    for (y, wy) in ys {
        for (x, wx) in xs.clone() {
            let w = wy * wx;
            if w <= 0.0 {
                continue;
            }
            let p = read(x, y);
            for k in 0..4 {
                sum[k] += p[k] * w;
            }
            total += w;
        }
    }
    if total <= 0.0 {
        return 0;
    }
    pack(sum.map(|s| s / total), alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    #[test]
    fn a_span_past_an_end_reads_the_pixel_there() {
        let read = |u0, u1| area_weights(u0, u1, 2, 5).collect::<Vec<_>>();
        assert_eq!(read(-3.0, 1.5), [(2, 1.0)]);
        assert_eq!(read(6.0, 9.0), [(5, 1.0)]);
        assert_eq!(read(4.5, 7.0), [(4, 0.5), (5, 1.0)]);
    }

    #[test]
    fn shrinking_row_by_row_stays_within_one_of_each_pixels_average() {
        let (w, h) = (97_u32, 83_u32);
        let data: Vec<u8> = (0..w * h * 4)
            .map(|i| u8::try_from(i.wrapping_mul(2654435761) >> 24).unwrap_or(0))
            .collect();
        let image = Image::new((w, h), data);
        let b = Bounds {
            x0: 3,
            y0: 2,
            x1: 90,
            y1: 80,
        };
        for (sx, sy) in [(1.5, 1.5), (1.17, 3.3), (4.0, 1.01), (7.25, 6.5)] {
            let mut shrink = Shrink::default();
            let us = (0..40).map(|i| 3.2 + i as f32 * sx);
            shrink.start(us.clone(), sx, sy, b);
            let mut out = [0; 40];
            for row in 0..30 {
                let v = 2.4 + row as f32 * sy;
                shrink.row(&image, (v, sy), b, 0.75, &mut out);
                for (i, &got) in out.iter().enumerate() {
                    let u = 3.2 + i as f32 * sx;
                    let want = area(&image, b, (u, v), (u + sx, v + sy), 0.75);
                    for (a, c) in got.to_be_bytes().into_iter().zip(want.to_be_bytes()) {
                        assert!(a.abs_diff(c) <= 1, "{got:08x} {want:08x} at {i}, {row}");
                    }
                }
            }
        }
    }

    #[test]
    fn shrinking_opaque_pixels_says_so_and_stays_within_one() {
        let (w, h) = (97_u32, 83_u32);
        let data: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let c = i.wrapping_mul(2654435761).to_le_bytes();
                [c[3], c[2], c[1], 255]
            })
            .collect();
        let image = Image::new((w, h), data);
        let b = Bounds {
            x0: 0,
            y0: 0,
            x1: 96,
            y1: 82,
        };
        let (sx, sy) = (1.5, 1.5);
        let mut shrink = Shrink::default();
        shrink.start((0..40).map(|i| i as f32 * sx), sx, sy, b);
        let mut out = [0; 40];
        for row in 0..30 {
            let v = row as f32 * sy;
            assert!(shrink.row(&image, (v, sy), b, 1.0, &mut out));
            for (i, &got) in out.iter().enumerate() {
                let u = i as f32 * sx;
                let want = area(&image, b, (u, v), (u + sx, v + sy), 1.0);
                for (a, c) in got.to_be_bytes().into_iter().zip(want.to_be_bytes()) {
                    assert!(a.abs_diff(c) <= 1, "{got:08x} {want:08x} at {i}, {row}");
                }
            }
        }
    }

    #[test]
    fn a_single_fast_read_matches_a_read_in_a_row() {
        let data: Vec<u8> = (0..16 * 16 * 4)
            .map(|i| u8::try_from((i * 37) % 256).unwrap_or(0))
            .collect();
        let image = Image::new((16, 16), data);
        let b = Bounds {
            x0: 0,
            y0: 0,
            x1: 15,
            y1: 15,
        };
        let columns: Vec<Taps> = (0..16).map(|x| Taps::at(x as f32 + 0.3, 0, 15)).collect();
        let mut out = vec![0; 16];
        bilinear_row(&image, &columns, Taps::at(7.6, 0, 15), 0.5, &mut out);
        for (x, got) in out.iter().enumerate() {
            let one = bilinear_fast(&image, b, x as f32 + 0.3, 7.6, 0.5);
            assert_eq!(*got, one);
        }
    }

    #[test]
    fn premul_cache_stays_tile_sized_and_skips_small_dirty_regions() {
        let mut cache = PremulCache::default();
        let tile = Image::new((256, 256), vec![127; 256 * 256 * 4]);
        assert!(cache.prepare(&tile, 100).is_none());
        assert!(cache.source.is_none());
        assert_eq!(
            cache.prepare(&tile, usize::MAX).expect("tile").len(),
            256 * 256
        );
        let pixels = cache.pixels.as_ptr();
        assert!(cache.prepare(&tile, usize::MAX).is_some());
        assert_eq!(
            cache.pixels.as_ptr(),
            pixels,
            "unchanged image reuses its conversion"
        );
        let large = Image::new((257, 256), vec![255; 257 * 256 * 4]);
        assert!(cache.prepare(&large, usize::MAX).is_none());
        assert!(cache.pixels.capacity() <= 256 * 256);
        let other = Image::new((200, 200), vec![255; 200 * 200 * 4]);
        assert!(cache.prepare(&other, usize::MAX).is_some());
        assert!(cache.pixels.capacity() <= 256 * 256);
    }

    #[test]
    fn transparent_pixels_do_not_tint() {
        let img = Image::new((2, 1), vec![255, 0, 0, 255, 0, 255, 0, 0]);
        let b = Bounds {
            x0: 0,
            y0: 0,
            x1: 1,
            y1: 0,
        };
        let mid = bilinear(&img, b, 1.0, 0.5, 1.0);
        assert_eq!(mid & 0x00FF_FFFF, 0x00FF_0000, "no green: {mid:08x}");
        assert_eq!(mid >> 24, 0x80);
    }

    #[test]
    fn opaque_rows_stay_within_one_of_the_float_read() {
        let data: Vec<u8> = (0..=255u8)
            .flat_map(|i| {
                [
                    i.wrapping_mul(37),
                    i.wrapping_mul(91),
                    i.wrapping_mul(13),
                    255,
                ]
            })
            .collect();
        let img = Image::new((16, 16), data);
        let columns: Vec<_> = (0..40)
            .map(|x| Taps::at(x as f32 * 0.37 + 0.2, 0, 15))
            .collect();
        let mut row = vec![0; columns.len()];
        for y in 0..40 {
            let y = Taps::at(y as f32 * 0.41 + 0.1, 0, 15);
            assert!(bilinear_row(&img, &columns, y, 1.0, &mut row));
            for (&got, &x) in row.iter().zip(&columns) {
                let want = bilinear_taps(&img, x, y, 1.0);
                for shift in [0, 8, 16, 24] {
                    let (a, b) = ((got >> shift) & 255, (want >> shift) & 255);
                    assert!(a.abs_diff(b) <= 1, "{got:08x} vs {want:08x}");
                }
            }
        }
    }

    /// A `width` x `height` image whose alphas cycle through 0, 1, 7, 128, 254, 255.
    fn translucent(width: u32, height: u32) -> Image {
        const ALPHAS: [u8; 6] = [0, 1, 7, 128, 254, 255];
        let data: Vec<u8> = (0..width * height)
            .flat_map(|i| {
                let i = usize::try_from(i).unwrap_or(0);
                let a = ALPHAS[(i * 5) % 6];
                let b = u8::try_from(i % 256).unwrap_or(0);
                [
                    b.wrapping_mul(37),
                    b.wrapping_mul(91),
                    b.wrapping_mul(13),
                    a,
                ]
            })
            .collect();
        Image::new((width, height), data)
    }

    #[test]
    fn translucent_rows_stay_within_one_of_the_float_read() {
        let img = translucent(16, 16);
        let columns: Vec<_> = (0..40)
            .map(|x| Taps::at(x as f32 * 0.37 + 0.2, 0, 15))
            .collect();
        let mut row = vec![0; columns.len()];
        for alpha in [1.0, 0.5, 0.01] {
            for y in 0..40 {
                let y = Taps::at(y as f32 * 0.41 + 0.1, 0, 15);
                bilinear_row(&img, &columns, y, alpha, &mut row);
                for (&got, &x) in row.iter().zip(&columns) {
                    let want = bilinear_taps(&img, x, y, alpha);
                    let (ga, wa) = (got >> 24, want >> 24);
                    assert!(ga.abs_diff(wa) <= 1, "{alpha}: {got:08x} vs {want:08x}");
                    // Colour is meaningless at zero alpha.
                    if ga > 0 && wa > 0 {
                        for shift in [0, 8, 16] {
                            let (a, b) = ((got >> shift) & 255, (want >> shift) & 255);
                            assert!(a.abs_diff(b) <= 1, "{alpha}: {got:08x} vs {want:08x}");
                        }
                    }
                }
            }
        }
    }
}
