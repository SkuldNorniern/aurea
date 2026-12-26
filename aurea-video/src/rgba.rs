//! YUV 4:2:0 to RGBA8: chroma upsampled between its samples (bilinear, weights 9-3-3-1) and the
//! conversion, in the integer steps of libwebp.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use crate::frame::Planes;
use crate::{YuvColors, YuvWeights};
use alloc::vec;

/// Factors for samples of a byte, and what to add for black and grey chroma.
struct Steps {
    luma: i32,
    red_v: i32,
    green_u: i32,
    green_v: i32,
    blue_u: i32,
    red: i32,
    green: i32,
    blue: i32,
}

impl Steps {
    /// Those of libwebp, for the default colours.
    const WEBP: Self = Self {
        luma: 19077,
        red_v: 26149,
        green_u: 6419,
        green_v: 13320,
        blue_u: 33050,
        red: -14234,
        green: 8708,
        blue: -17685,
    };

    fn new(colors: YuvColors) -> Self {
        let YuvWeights {
            black,
            luma,
            red_v,
            green_u,
            green_v,
            blue_u,
            ..
        } = colors.weights();
        let step = |weight: f32| (weight * 16384.0 + 0.5) as i32;
        let [luma, red_v, green_u, green_v, blue_u] =
            [luma, red_v, green_u, green_v, blue_u].map(step);
        // the product with the sample black or grey has, less a half for rounding
        let black = (black * 255.0 * luma as f32 / 256.0) as i32 - 32;
        Self {
            luma,
            red_v,
            green_u,
            green_v,
            blue_u,
            red: -black - red_v / 2,
            green: -black + (green_u + green_v) / 2,
            blue: -black - blue_u / 2,
        }
    }

    /// The colour of one sample.
    #[inline(always)]
    fn rgb(&self, y: u8, u: u8, v: u8) -> [u8; 4] {
        let scaled = |value: u8, by: i32| (i32::from(value) * by) >> 8;
        let byte = |value: i32| (value >> 6).clamp(0, 255) as u8;
        let y = scaled(y, self.luma);
        [
            byte(y + scaled(v, self.red_v) + self.red),
            byte(y - scaled(u, self.green_u) - scaled(v, self.green_v) + self.green),
            byte(y + scaled(u, self.blue_u) + self.blue),
            255,
        ]
    }
}

/// The `width` by `height` picture at the top left of the planes, as RGBA8 with opaque alpha, in
/// `out` of its size.
pub(crate) fn convert(planes: &Planes, colors: YuvColors, size: (usize, usize), out: &mut [u8]) {
    if colors == YuvColors::default() {
        // constants, for the compiler to build into the loop
        convert_by(&Steps::WEBP, planes, size, out);
    } else {
        convert_by(&Steps::new(colors), planes, size, out);
    }
}

#[inline(always)]
fn convert_by(steps: &Steps, planes: &Planes, (width, height): (usize, usize), out: &mut [u8]) {
    let span = width.div_ceil(2);
    let rows = height.div_ceil(2);
    // each chroma row, a pair of samples wider than the picture at most
    let (mut u, mut v) = (vec![0; span * 2], vec![0; span * 2]);
    for (y, line) in out.chunks_exact_mut(width * 4).enumerate() {
        // the chroma row this one lies in, and the one on its other side
        let near = y / 2;
        let far = if y % 2 == 0 {
            near.saturating_sub(1)
        } else {
            (near + 1).min(rows - 1)
        };
        let row = |plane: &[u8], row: usize, out: &mut [u8]| {
            let at = |row: usize| &plane[row * planes.uv_stride..][..span];
            upsample(at(row), at(far), out);
        };
        row(&planes.u, near, &mut u);
        row(&planes.v, near, &mut v);
        let luma = &planes.y[y * planes.y_stride..][..width];
        let samples = luma.iter().zip(u.iter().zip(&v));
        for (pixel, (y, (u, v))) in line.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
            *pixel = steps.rgb(*y, *u, *v);
        }
    }
}

/// One row of chroma, two samples for each of `near`, the row it lies in. `far` is the row on its
/// other side.
fn upsample(near: &[u8], far: &[u8], out: &mut [u8]) {
    let last = near.len() - 1;
    let ends = |i: usize| ((3 * u16::from(near[i]) + u16::from(far[i]) + 2) >> 2) as u8;
    out[0] = ends(0);
    out[2 * last + 1] = ends(last);
    let pairs = out[1..=2 * last].as_chunks_mut::<2>().0;
    let sides = near.windows(2).zip(far.windows(2));
    for (pair, (near, far)) in pairs.iter_mut().zip(sides) {
        let [a, b] = [u16::from(near[0]), u16::from(near[1])];
        let [c, d] = [u16::from(far[0]), u16::from(far[1])];
        // rounded twice, as libwebp does
        let inward = (a + 3 * b + 3 * c + d + 8) >> 3;
        let outward = (3 * a + b + c + 3 * d + 8) >> 3;
        *pair = [((inward + a) >> 1) as u8, ((outward + b) >> 1) as u8];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::YuvMatrix;

    #[test]
    fn primaries_come_back_from_the_samples_each_standard_gives_them() {
        for matrix in [YuvMatrix::Bt601, YuvMatrix::Bt709, YuvMatrix::Bt2020] {
            for full_range in [false, true] {
                let colors = YuvColors::new(matrix, full_range);
                let (red, blue) = match matrix {
                    YuvMatrix::Bt601 => (0.299, 0.114),
                    YuvMatrix::Bt709 => (0.2126, 0.0722),
                    YuvMatrix::Bt2020 => (0.2627, 0.0593),
                };
                let (black, luma, chroma) = if full_range {
                    (0.0, 255.0, 255.0)
                } else {
                    (16.0, 219.0, 224.0)
                };
                for bits in 0..8 {
                    let on = |bit: i32| f32::from(u8::from(bits >> bit & 1 == 1));
                    let [r, g, b] = [on(0), on(1), on(2)];
                    let y = red * r + (1.0 - red - blue) * g + blue * b;
                    let u = (b - y) / (2.0 - 2.0 * blue) * chroma + 128.0;
                    let v = (r - y) / (2.0 - 2.0 * red) * chroma + 128.0;
                    let byte = |value: f32| (value + 0.5).min(255.0) as u8;
                    let got = Steps::new(colors).rgb(byte(y * luma + black), byte(u), byte(v));
                    for (got, want) in got.into_iter().zip([r, g, b]) {
                        let apart = (f32::from(got) - want * 255.0).abs();
                        assert!(apart <= 2.0, "{colors:?} {bits:03b}: {got} for {want}");
                    }
                }
            }
        }
    }
}
