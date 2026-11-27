//! Inverse DCT of one dequantized 8x8 block. The basis is a constant table, so no trigonometry
//! is needed at decode time.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use core::f32::consts::FRAC_1_SQRT_2;

/// `BASIS[x][u]` is `c(u) * cos((2x + 1) u pi / 16)` with `c(0) = 1 / sqrt(2)`, else 1.
const BASIS: [[f32; 8]; 8] = [
    [
        FRAC_1_SQRT_2,
        0.9807853,
        0.9238795,
        0.8314696,
        FRAC_1_SQRT_2,
        0.5555702,
        0.3826834,
        0.1950903,
    ],
    [
        FRAC_1_SQRT_2,
        0.8314696,
        0.3826834,
        -0.1950903,
        -FRAC_1_SQRT_2,
        -0.9807853,
        -0.9238795,
        -0.5555702,
    ],
    [
        FRAC_1_SQRT_2,
        0.5555702,
        -0.3826834,
        -0.9807853,
        -FRAC_1_SQRT_2,
        0.1950903,
        0.9238795,
        0.8314696,
    ],
    [
        FRAC_1_SQRT_2,
        0.1950903,
        -0.9238795,
        -0.5555702,
        FRAC_1_SQRT_2,
        0.8314696,
        -0.3826834,
        -0.9807853,
    ],
    [
        FRAC_1_SQRT_2,
        -0.1950903,
        -0.9238795,
        0.5555702,
        FRAC_1_SQRT_2,
        -0.8314696,
        -0.3826834,
        0.9807853,
    ],
    [
        FRAC_1_SQRT_2,
        -0.5555702,
        -0.3826834,
        0.9807853,
        -FRAC_1_SQRT_2,
        -0.1950903,
        0.9238795,
        -0.8314696,
    ],
    [
        FRAC_1_SQRT_2,
        -0.8314696,
        0.3826834,
        0.1950903,
        -FRAC_1_SQRT_2,
        0.9807853,
        -0.9238795,
        0.5555702,
    ],
    [
        FRAC_1_SQRT_2,
        -0.9807853,
        0.9238795,
        -0.8314696,
        FRAC_1_SQRT_2,
        -0.5555702,
        0.3826834,
        -0.1950903,
    ],
];

/// Inverse transform of `input` (natural order) scaled by `quant`, into 8x8 samples with the
/// level shift applied.
pub(super) fn idct(input: &[i32], quant: &[u16; 64], out: &mut [u8; 64]) {
    let mut values = [0f32; 64];
    for ((value, &coefficient), &step) in values.iter_mut().zip(input).zip(quant) {
        *value = coefficient as f32 * f32::from(step);
    }
    let mut temp = [0f32; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0.0;
            for u in 0..8 {
                sum += BASIS[x][u] * values[y * 8 + u];
            }
            temp[y * 8 + x] = sum;
        }
    }
    for x in 0..8 {
        for y in 0..8 {
            let mut sum = 0.0;
            for v in 0..8 {
                sum += BASIS[y][v] * temp[v * 8 + x];
            }
            out[y * 8 + x] = to_byte(sum / 4.0 + 128.0);
        }
    }
}

/// Rounds to the nearest 8-bit level, saturating at both ends.
pub(super) fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 255.0) + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dc_only_block_is_flat_at_its_level() {
        let mut block = [0u8; 64];
        let mut coefficients = [0i32; 64];
        coefficients[0] = 80;
        idct(&coefficients, &[1; 64], &mut block);
        assert!(block.iter().all(|&v| v == 138), "{block:?}");
    }

    #[test]
    fn levels_saturate_and_round_half_up() {
        assert_eq!(to_byte(-4.0), 0);
        assert_eq!(to_byte(300.0), 255);
        assert_eq!(to_byte(254.4), 254);
        assert_eq!(to_byte(254.5), 255);
    }
}
