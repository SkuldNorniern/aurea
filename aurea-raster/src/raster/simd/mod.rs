//! Source-over of one sRGB colour across a row at a constant alpha. The scalar formula is the
//! definition; the SIMD kernels run it lane by lane and must give the same bytes.

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[allow(unsafe_code)]
mod aarch64;

/// Spans shorter than this stay on the scalar path.
pub(crate) const MIN_SPAN: usize = 32;

/// `dst` with `rgb` (`0x00RRGGBB`) composited over it at `alpha` (`0..=255`), in sRGB. Colour
/// channels mix as `(s * a + d * (255 - a) + 127) / 255`; alpha accumulates over the destination.
pub(crate) fn over_scalar(dst: u32, rgb: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return dst;
    }
    let da = (dst >> 24) & 0xff;
    if alpha == 255 || da == 0 {
        return (alpha << 24) | rgb;
    }
    let out_a = alpha + ((255 - alpha) * da) / 255;
    let mix = |shift: u32| {
        let s = (rgb >> shift) & 0xff;
        let d = (dst >> shift) & 0xff;
        (s * alpha + d * (255 - alpha) + 127) / 255
    };
    (out_a << 24) | (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

/// Source-over of `rgb` at `alpha` across `pixels`, bit-identical to [`over_scalar`] per pixel.
pub(crate) fn over_const(pixels: &mut [u32], rgb: u32, alpha: u8) {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    x86::over_const(pixels, rgb, alpha);
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    aarch64::over_const(pixels, rgb, alpha);
    #[cfg(not(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        all(target_arch = "aarch64", target_feature = "neon")
    )))]
    {
        for p in pixels {
            *p = over_scalar(*p, rgb, u32::from(alpha));
        }
    }
}

/// The pixel-wise and per-kernel checks: every row length in `0..=140` and one large row, every
/// alpha, and destinations that include fully transparent ones.
#[cfg(test)]
pub(crate) fn assert_matches_scalar(kernel: impl Fn(&mut [u32], u32, u8)) {
    use alloc::vec::Vec;
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut lengths: Vec<usize> = (0..=140).collect();
    lengths.push(4099);
    for &len in &lengths {
        for alpha in 0..=255u8 {
            let dst: Vec<u32> = (0..len)
                .map(|_| {
                    let r = next();
                    let a = if r % 5 == 0 {
                        0
                    } else {
                        u32::try_from((r >> 8) & 0xff).unwrap_or(0)
                    };
                    let rgb = u32::try_from((r >> 16) & 0x00ff_ffff).unwrap_or(0);
                    (a << 24) | rgb
                })
                .collect();
            let rgb = u32::try_from(next() & 0x00ff_ffff).unwrap_or(0);
            let want: Vec<u32> = dst
                .iter()
                .map(|&d| over_scalar(d, rgb, u32::from(alpha)))
                .collect();
            let mut got = dst;
            kernel(&mut got, rgb, alpha);
            assert_eq!(got, want, "len {len} alpha {alpha} rgb {rgb:06x}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `255 * 255 + 127`, the largest sum a lane holds.
    const MAX_SUM: u32 = 65_152;

    #[test]
    fn floor_div_255_is_exact_over_the_mix_range() {
        for t in 0..=MAX_SUM {
            assert_eq!((t + 1 + (t >> 8)) >> 8, t / 255, "t {t}");
        }
    }

    #[test]
    fn the_dispatched_span_matches_the_scalar_over() {
        assert_matches_scalar(over_const);
    }
}
