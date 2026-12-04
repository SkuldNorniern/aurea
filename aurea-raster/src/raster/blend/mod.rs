//! Pixel-level blend modes for compositing.

mod tables;

use self::tables::{LINEAR_TO_SRGB, SRGB_TO_LINEAR, SRGB_TO_LINEAR_12};
use crate::math::sqrt;
use crate::numeric::f32_to_u32_clamped;
use crate::numeric::f32_to_usize_clamped;
use crate::paint::BlendMode;
use crate::raster::simd;

/// The space a blend mixes channel values in. `Srgb` mixes the stored sRGB values directly, the
/// way the surface is encoded; `Linear` decodes them to linear light, mixes, and encodes again.
/// Frames blend in `Linear` by default, as ZenGPU does on an sRGB surface.
///
/// ```
/// use aurea_raster::raster::blend::BlendSpace;
///
/// assert_eq!(BlendSpace::default(), BlendSpace::Linear);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendSpace {
    /// Mixes the stored sRGB values, as the wgpu backend does.
    Srgb,
    /// Mixes in linear light.
    #[default]
    Linear,
}

#[allow(clippy::cast_possible_truncation)]
const IDENTITY_TO_LINEAR: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = i as u16;
        i += 1;
    }
    table
};

#[allow(clippy::cast_possible_truncation)]
const IDENTITY_TO_SRGB: [u8; 4097] = {
    let mut table = [0u8; 4097];
    let mut i = 0;
    while i < 4097 {
        table[i] = if i < 255 { i as u8 } else { 255 };
        i += 1;
    }
    table
};

/// Decodes an sRGB channel to linear light, `0.0..=1.0`.
///
/// ```
/// use aurea_raster::raster::blend::srgb_to_linear;
///
/// assert_eq!(srgb_to_linear(0), 0.0);
/// assert!((srgb_to_linear(255) - 1.0).abs() < 1e-6);
/// ```
pub fn srgb_to_linear(c: u8) -> f32 {
    SRGB_TO_LINEAR[usize::from(c)]
}

/// Encodes linear light (`0.0..=1.0`, clamped) to an sRGB channel, `0..=255`.
///
/// ```
/// use aurea_raster::raster::blend::linear_to_srgb_u8;
///
/// assert_eq!(linear_to_srgb_u8(2.0), 255);
/// ```
#[inline]
pub fn linear_to_srgb_u8(c: f32) -> u32 {
    let idx = f32_to_usize_clamped(c.clamp(0.0, 1.0) * 4096.0);
    u32::from(LINEAR_TO_SRGB[idx])
}

/// Both tables for one space, fetched once per run of pixels.
///
/// ```
/// use aurea_raster::raster::blend::{BlendSpace, LinearLuts};
///
/// let srgb = LinearLuts::get(BlendSpace::Srgb);
/// assert_eq!(srgb.linear(200), 200);
/// ```
#[derive(Clone, Copy)]
pub struct LinearLuts {
    space: BlendSpace,
    to_linear: &'static [u16; 256],
    to_srgb: &'static [u8; 4097],
}

impl LinearLuts {
    /// Loads both tables for `space`. In sRGB space the "linear" values are the stored channels.
    pub fn get(space: BlendSpace) -> Self {
        match space {
            BlendSpace::Linear => Self {
                space,
                to_linear: &SRGB_TO_LINEAR_12,
                to_srgb: &LINEAR_TO_SRGB,
            },
            BlendSpace::Srgb => Self {
                space,
                to_linear: &IDENTITY_TO_LINEAR,
                to_srgb: &IDENTITY_TO_SRGB,
            },
        }
    }

    /// The space these tables mix in.
    #[inline]
    pub fn space(self) -> BlendSpace {
        self.space
    }

    /// `c` in linear light, `0..=4096`. In sRGB space, `0..=255`.
    #[inline]
    pub fn linear(self, c: u8) -> u32 {
        u32::from(self.to_linear[usize::from(c)])
    }

    /// `src` (linear, `0..=4096`) over `dst` (sRGB) by `coverage` out of 255. Mixed in linear
    /// light, then encoded back to sRGB.
    #[inline]
    pub fn mix(self, src: u32, dst: u8, coverage: u8) -> u32 {
        let c = u32::from(coverage);
        let d = self.linear(dst);
        let v = (src * c + d * (255 - c) + 127) / 255;
        u32::from(self.to_srgb[(v as usize).min(4096)])
    }
}

/// Precomputed linear-light source channels for a constant-color span.
///
/// ```
/// use aurea_raster::raster::blend::{BlendSpace, ConstSrc};
///
/// let src = ConstSrc::new(0x80ff_ffff, BlendSpace::Srgb);
/// assert_eq!(src.over(0xff00_0000), 0xff80_8080);
/// let mut row = [0xff00_0000u32; 3];
/// src.over_span(&mut row);
/// assert_eq!(row, [0xff80_8080; 3]);
/// ```
#[derive(Clone, Copy)]
pub struct ConstSrc {
    space: BlendSpace,
    rgb: u32,
    /// Source alpha, `0..=255`.
    pub sa: u32,
    /// Destination factor, `(255 - sa) / 255`.
    pub da_scale: f32,
    /// Red, in linear light.
    pub lr: f32,
    /// Green, in linear light.
    pub lg: f32,
    /// Blue, in linear light.
    pub lb: f32,
    /// Source alpha as coverage, `0.0..=1.0`.
    pub cov: f32,
    /// Red, green and blue in linear light, `0..=4096`, for the integer mix onto opaque pixels.
    l12: [u32; 3],
    to_linear: &'static [f32; 256],
    to_srgb: &'static [u8; 4097],
}

impl ConstSrc {
    /// Precomputes the channels of the packed `0xAARRGGBB` color `src`.
    #[inline]
    pub fn new(src: u32, space: BlendSpace) -> Self {
        let sa = sa(src);
        let cov = sa as f32 / 255.0;
        Self {
            space,
            rgb: src & 0x00ff_ffff,
            sa,
            da_scale: (255 - sa) as f32 / 255.0,
            lr: srgb_to_linear(sr8(src)),
            lg: srgb_to_linear(sg8(src)),
            lb: srgb_to_linear(sb8(src)),
            cov,
            l12: [sr8(src), sg8(src), sb8(src)]
                .map(|c| u32::from(SRGB_TO_LINEAR_12[usize::from(c)])),
            to_linear: &SRGB_TO_LINEAR,
            to_srgb: &LINEAR_TO_SRGB,
        }
    }

    /// Composites this source onto `dst` at `alpha`, `0..=255`, in the space it was made for.
    #[inline]
    pub fn over_at_alpha(self, dst: u32, alpha: u32) -> u32 {
        if self.space == BlendSpace::Srgb {
            return simd::over_scalar(dst, self.rgb, alpha);
        }
        if alpha == 0 {
            return dst;
        }
        let da = da(dst);
        if alpha == 255 || da == 0 {
            return (alpha << 24) | self.rgb;
        }
        if da == 255 {
            // onto an opaque pixel: integer mix of 12-bit linear values, no float work
            let inv = 255 - alpha;
            let mix = |src: u32, dst: u8| {
                let d = u32::from(SRGB_TO_LINEAR_12[usize::from(dst)]);
                u32::from(self.to_srgb[((src * alpha + d * inv + 127) / 255) as usize])
            };
            let out_r = mix(self.l12[0], dr8(dst));
            let out_g = mix(self.l12[1], dg8(dst));
            let out_b = mix(self.l12[2], db8(dst));
            return 0xff00_0000 | (out_r << 16) | (out_g << 8) | out_b;
        }
        let out_a = alpha + ((255 - alpha) * da) / 255;
        if out_a == 0 {
            return 0;
        }
        let cov = if da == 255 {
            alpha as f32 / 255.0
        } else {
            (alpha * 255) as f32 / (alpha * 255 + (255 - alpha) * da) as f32
        };
        let inv = 1.0 - cov;
        let mix = |src: f32, dst: u8| {
            let c = src * cov + self.to_linear[usize::from(dst)] * inv;
            u32::from(self.to_srgb[f32_to_usize_clamped(c.clamp(0.0, 1.0) * 4096.0)])
        };
        let out_r = mix(self.lr, dr8(dst));
        let out_g = mix(self.lg, dg8(dst));
        let out_b = mix(self.lb, db8(dst));
        (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
    }

    /// Composites this constant source over a run of pixels, at its own alpha.
    #[inline]
    pub fn over_span(self, pixels: &mut [u32]) {
        self.over_span_at_alpha(pixels, self.sa);
    }

    /// [`Self::over_span`] at a per-span alpha, in `0..=255`.
    #[inline]
    pub fn over_span_at_alpha(self, pixels: &mut [u32], alpha: u32) {
        if self.space == BlendSpace::Srgb && pixels.len() >= simd::MIN_SPAN {
            let alpha = u8::try_from(alpha.min(255)).unwrap_or(u8::MAX);
            simd::over_const(pixels, self.rgb, alpha);
            return;
        }
        let Some(&first) = pixels.first() else {
            return;
        };
        let (mut last_dst, mut last_out) = (first, self.over_at_alpha(first, alpha));
        for p in pixels {
            if *p != last_dst {
                last_dst = *p;
                last_out = self.over_at_alpha(last_dst, alpha);
            }
            *p = last_out;
        }
    }

    /// Composites this constant source onto one destination pixel, at its own alpha.
    #[inline]
    pub fn over(self, dst: u32) -> u32 {
        self.over_at_alpha(dst, self.sa)
    }
}

/// Composites packed `0xAARRGGBB` `src` onto `dst` with `mode`, mixing in `space`. Normal mode is
/// source over.
///
/// ```
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::raster::blend::{BlendSpace, blend_pixel};
///
/// // half-transparent white over opaque black gives mid grey
/// let out = blend_pixel(0x80ff_ffff, 0xff00_0000, BlendMode::Normal, BlendSpace::Srgb);
/// assert_eq!(out, 0xff80_8080);
/// ```
pub fn blend_pixel(src: u32, dst: u32, mode: BlendMode, space: BlendSpace) -> u32 {
    if mode == BlendMode::Normal {
        return blend_over(src, dst, space);
    }
    let source_alpha = sa(src);
    let dest_alpha = da(dst);
    if source_alpha == 0 {
        return dst;
    }
    if dest_alpha == 0 {
        return src;
    }
    let blended = blend_opaque(src | 0xff00_0000, dst | 0xff00_0000, mode);
    if source_alpha == 255 && dest_alpha == 255 {
        return blended;
    }
    let overlap = source_alpha * dest_alpha;
    let source_only = source_alpha * (255 - dest_alpha);
    let dest_only = dest_alpha * (255 - source_alpha);
    let total = overlap + source_only + dest_only;
    let channel = |s: u32, d: u32, b: u32| {
        (s * source_only + d * dest_only + b * overlap + total / 2) / total
    };
    ((total / 255) << 24)
        | (channel(sr(src), dr(dst), sr(blended)) << 16)
        | (channel(sg(src), dg(dst), sg(blended)) << 8)
        | channel(sb(src), db(dst), sb(blended))
}

fn blend_opaque(src: u32, dst: u32, mode: BlendMode) -> u32 {
    match mode {
        BlendMode::Normal => blend_over(src, dst, BlendSpace::Srgb),
        BlendMode::Multiply => blend_multiply(src, dst),
        BlendMode::Screen => blend_screen(src, dst),
        BlendMode::Overlay => blend_overlay(src, dst),
        BlendMode::Darken => blend_darken(src, dst),
        BlendMode::Lighten => blend_lighten(src, dst),
        BlendMode::ColorDodge => blend_color_dodge(src, dst),
        BlendMode::ColorBurn => blend_color_burn(src, dst),
        BlendMode::HardLight => blend_hard_light(src, dst),
        BlendMode::SoftLight => blend_soft_light(src, dst),
        BlendMode::Difference => blend_difference(src, dst),
        BlendMode::Exclusion => blend_exclusion(src, dst),
    }
}

fn sr(src: u32) -> u32 {
    (src >> 16) & 0xff
}
fn sg(src: u32) -> u32 {
    (src >> 8) & 0xff
}
fn sb(src: u32) -> u32 {
    src & 0xff
}
fn sa(src: u32) -> u32 {
    (src >> 24) & 0xff
}
fn sr8(src: u32) -> u8 {
    ((src >> 16) & 0xff) as u8
}
fn sg8(src: u32) -> u8 {
    ((src >> 8) & 0xff) as u8
}
fn sb8(src: u32) -> u8 {
    (src & 0xff) as u8
}
fn dr8(dst: u32) -> u8 {
    ((dst >> 16) & 0xff) as u8
}
fn dg8(dst: u32) -> u8 {
    ((dst >> 8) & 0xff) as u8
}
fn db8(dst: u32) -> u8 {
    (dst & 0xff) as u8
}
fn dr(dst: u32) -> u32 {
    (dst >> 16) & 0xff
}
fn dg(dst: u32) -> u32 {
    (dst >> 8) & 0xff
}
fn db(dst: u32) -> u32 {
    dst & 0xff
}
fn da(dst: u32) -> u32 {
    (dst >> 24) & 0xff
}

fn blend_over(src: u32, dst: u32, space: BlendSpace) -> u32 {
    let sa = sa(src);
    if sa >= 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    ConstSrc::new(src, space).over(dst)
}

fn blend_multiply(src: u32, dst: u32) -> u32 {
    let sa = sa(src);
    let da = da(dst);
    let out_a = (sa * da) / 255;
    if out_a == 0 {
        return 0;
    }
    let out_r = (sr(src) * dr(dst)) / 255;
    let out_g = (sg(src) * dg(dst)) / 255;
    let out_b = (sb(src) * db(dst)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_screen(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = 255 - ((255 - sr) * (255 - dr)) / 255;
    let out_g = 255 - ((255 - sg) * (255 - dg)) / 255;
    let out_b = 255 - ((255 - sb) * (255 - db)) / 255;
    let out_a = 255 - ((255 - sa) * (255 - da)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_overlay(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = overlay_channel(sr, dr);
    let out_g = overlay_channel(sg, dg);
    let out_b = overlay_channel(sb, db);
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn overlay_channel(s: u32, d: u32) -> u32 {
    if d < 128 {
        (2 * s * d) / 255
    } else {
        255 - (2 * (255 - s) * (255 - d)) / 255
    }
}

fn blend_darken(src: u32, dst: u32) -> u32 {
    let sa = sa(src);
    let da = da(dst);
    let out_a = sa + (da * (255 - sa)) / 255;
    if out_a == 0 {
        return 0;
    }
    let out_r = sr(src).min(dr(dst));
    let out_g = sg(src).min(dg(dst));
    let out_b = sb(src).min(db(dst));
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_lighten(src: u32, dst: u32) -> u32 {
    let sa = sa(src);
    let da = da(dst);
    let out_a = sa + (da * (255 - sa)) / 255;
    if out_a == 0 {
        return 0;
    }
    let out_r = sr(src).max(dr(dst));
    let out_g = sg(src).max(dg(dst));
    let out_b = sb(src).max(db(dst));
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_color_dodge(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = dodge_channel(sr, dr);
    let out_g = dodge_channel(sg, dg);
    let out_b = dodge_channel(sb, db);
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_color_burn(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = burn_channel(sr, dr);
    let out_g = burn_channel(sg, dg);
    let out_b = burn_channel(sb, db);
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

/// `d / (1 - s)`, at most white.
fn dodge_channel(s: u32, d: u32) -> u32 {
    if s >= 255 {
        return if d == 0 { 0 } else { 255 };
    }
    (d * 255 / (255 - s)).min(255)
}

/// `1 - (1 - d) / s`, at least black.
fn burn_channel(s: u32, d: u32) -> u32 {
    if s == 0 {
        return if d == 255 { 255 } else { 0 };
    }
    255 - ((255 - d) * 255 / s).min(255)
}

fn blend_hard_light(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = overlay_channel(dr, sr);
    let out_g = overlay_channel(dg, sg);
    let out_b = overlay_channel(db, sb);
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_soft_light(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = soft_light_channel(sr, dr);
    let out_g = soft_light_channel(sg, dg);
    let out_b = soft_light_channel(sb, db);
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn soft_light_channel(s: u32, d: u32) -> u32 {
    let s = s as f32 / 255.0;
    let d = d as f32 / 255.0;
    let r = if s <= 0.5 {
        d * (1.0 - (1.0 - 2.0 * s) * (1.0 - d))
    } else {
        d * (1.0
            + (2.0 * s - 1.0)
                * (if d <= 0.25 {
                    ((16.0 * d - 12.0) * d + 4.0) * d
                } else {
                    sqrt(d) - d
                }))
    };
    f32_to_u32_clamped(r * 255.0)
}

fn blend_difference(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = sr.abs_diff(dr);
    let out_g = sg.abs_diff(dg);
    let out_b = sb.abs_diff(db);
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

fn blend_exclusion(src: u32, dst: u32) -> u32 {
    let sr = sr(src);
    let sg = sg(src);
    let sb = sb(src);
    let sa = sa(src);
    let dr = dr(dst);
    let dg = dg(dst);
    let db = db(dst);
    let da = da(dst);
    let out_r = sr + dr - (2 * sr * dr) / 255;
    let out_g = sg + dg - (2 * sg * dg) / 255;
    let out_b = sb + db - (2 * sb * db) / 255;
    let out_a = sa + (da * (255 - sa)) / 255;
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::BlendMode;
    use alloc::vec::Vec;

    #[test]
    fn srgb_source_over_mixes_channels_by_integer_coverage() {
        let src = rgba(250, 10, 77, 0);
        for alpha in [1u32, 64, 128, 200, 254] {
            for held in [0u32, 100, 255] {
                let dst = (held << 24) | rgba(30, 140, 220, 0);
                let got = ConstSrc::new(src, BlendSpace::Srgb).over_at_alpha(dst, alpha);
                let expected = if held == 0 {
                    (alpha << 24) | (src & 0x00ff_ffff)
                } else {
                    let mix = |s: u32, d: u32| (s * alpha + d * (255 - alpha) + 127) / 255;
                    let rgb = (mix(0xfa, 30) << 16) | (mix(10, 140) << 8) | mix(77, 220);
                    ((alpha + held * (255 - alpha) / 255) << 24) | rgb
                };
                assert_eq!(got, expected, "alpha {alpha}, held {held}");
            }
        }
    }

    #[test]
    fn dodging_by_black_and_burning_by_white_change_nothing() {
        for d in [0u8, 1, 37, 128, 200, 255] {
            let dst = rgba(d, d / 2, 255 - d, 255);
            let black = rgba(0, 0, 0, 255);
            let white = rgba(255, 255, 255, 255);
            assert_eq!(
                blend_pixel(black, dst, BlendMode::ColorDodge, BlendSpace::Srgb),
                dst
            );
            assert_eq!(
                blend_pixel(white, dst, BlendMode::ColorBurn, BlendSpace::Srgb),
                dst
            );
        }
        // mid grey: 128 / (1 - 128/255) is past white, 1 - 127 / (128/255) leaves 2
        let grey = rgba(128, 128, 128, 255);
        assert_eq!(
            blend_pixel(grey, grey, BlendMode::ColorDodge, BlendSpace::Srgb),
            rgba(255, 255, 255, 255)
        );
        assert_eq!(
            blend_pixel(grey, grey, BlendMode::ColorBurn, BlendSpace::Srgb),
            rgba(2, 2, 2, 255)
        );
    }

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
        (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
    }

    #[test]
    fn span_blending_matches_pixel_blending() {
        let row: Vec<u32> = (0..64u8)
            .map(|i| match i / 8 {
                0 | 3 => rgba(20, 20, 24, 255),
                1 => rgba(200, 40, 10, 128),
                2 => 0,
                _ => rgba(i.wrapping_mul(7), i.wrapping_mul(13), 90, i.wrapping_mul(5)),
            })
            .collect();
        for src in [
            rgba(90, 160, 220, 200),
            rgba(255, 0, 0, 1),
            rgba(10, 250, 30, 254),
        ] {
            let source = ConstSrc::new(src, BlendSpace::Linear);
            for alpha in [0, 1, 77, 200, 255] {
                let mut span = row.clone();
                source.over_span_at_alpha(&mut span, alpha);
                let each: Vec<u32> = row
                    .iter()
                    .map(|&d| source.over_at_alpha(d, alpha))
                    .collect();
                assert_eq!(span, each, "src {src:08x} at {alpha}");
            }
            let mut span = row.clone();
            source.over_span(&mut span);
            let each: Vec<u32> = row
                .iter()
                .map(|&d| blend_pixel(src, d, BlendMode::Normal, BlendSpace::Linear))
                .collect();
            assert_eq!(span, each, "src {src:08x}");
        }
    }

    const MODES: [BlendMode; 12] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
    ];

    #[test]
    fn transparent_colors_do_not_affect_compositing() {
        let src = rgba(210, 50, 130, 128);
        let dst = rgba(30, 160, 90, 96);
        for mode in MODES {
            assert_eq!(
                blend_pixel(rgba(250, 10, 200, 0), dst, mode, BlendSpace::Linear),
                dst,
                "{mode:?}"
            );
            assert_eq!(
                blend_pixel(src, rgba(10, 250, 20, 0), mode, BlendSpace::Linear),
                src,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn blend_modes_use_source_over_alpha() {
        for mode in MODES {
            for source_alpha in [1u8, 64, 128, 254, 255] {
                for dest_alpha in [1u8, 96, 128, 254, 255] {
                    let actual = blend_pixel(
                        rgba(200, 80, 20, source_alpha),
                        rgba(20, 100, 220, dest_alpha),
                        mode,
                        BlendSpace::Linear,
                    );
                    let expected = u32::from(source_alpha)
                        + (255 - u32::from(source_alpha)) * u32::from(dest_alpha) / 255;
                    assert_eq!(actual >> 24, expected, "{mode:?}");
                }
            }
        }
    }

    #[test]
    fn normal_translucent_layers_preserve_straight_rgb() {
        let src = rgba(255, 0, 0, 128);
        assert_eq!(
            blend_pixel(src, 0, BlendMode::Normal, BlendSpace::Linear),
            src
        );
        let result = blend_pixel(
            src,
            rgba(0, 0, 255, 128),
            BlendMode::Normal,
            BlendSpace::Linear,
        );
        assert_eq!(result >> 24, 191);
        assert_eq!(ConstSrc::new(src, BlendSpace::Linear).over(0), src);
    }

    #[test]
    fn hoisting_the_source_colour_changes_nothing() {
        let destinations = [
            rgba(0, 0, 0, 255),
            rgba(255, 255, 255, 255),
            rgba(30, 33, 40, 255),
            rgba(120, 200, 255, 128),
            rgba(0, 0, 0, 0),
        ];

        for (r, g, b) in [(120u8, 200u8, 255u8), (255, 0, 0), (10, 200, 40)] {
            for alpha in [1u8, 26, 64, 128, 200, 254] {
                let src = rgba(r, g, b, alpha);
                let hoisted = ConstSrc::new(rgba(r, g, b, 255), BlendSpace::Linear);

                for dst in destinations {
                    let direct = blend_pixel(src, dst, BlendMode::Normal, BlendSpace::Linear);
                    let via_const = hoisted.over_at_alpha(dst, u32::from(alpha));
                    assert_eq!(
                        direct, via_const,
                        "src {r},{g},{b} at alpha {alpha} over {dst:#010x}"
                    );
                }
            }
        }
    }
}
