//! The inverse Walsh-Hadamard transform of the Y2 block and the inverse DCT of each 4x4 block
//! (RFC 6386 section 14). Intermediate values are 16-bit, as in the reference decoder.
use crate::webp::wrap::Low;

/// Inverts the Y2 block: 16 coefficients in, the 16 luma DC values out, in raster order.
pub(crate) fn walsh(input: &[i16], output: &mut [i16; 16]) {
    let mut tmp = [0i16; 16];
    for i in 0..4 {
        let a1 = i32::from(input[i]) + i32::from(input[12 + i]);
        let b1 = i32::from(input[4 + i]) + i32::from(input[8 + i]);
        let c1 = i32::from(input[4 + i]) - i32::from(input[8 + i]);
        let d1 = i32::from(input[i]) - i32::from(input[12 + i]);
        tmp[i] = (a1 + b1).low_i16();
        tmp[4 + i] = (c1 + d1).low_i16();
        tmp[8 + i] = (a1 - b1).low_i16();
        tmp[12 + i] = (d1 - c1).low_i16();
    }
    for i in 0..4 {
        let row = &tmp[4 * i..4 * i + 4];
        let a1 = i32::from(row[0]) + i32::from(row[3]);
        let b1 = i32::from(row[1]) + i32::from(row[2]);
        let c1 = i32::from(row[1]) - i32::from(row[2]);
        let d1 = i32::from(row[0]) - i32::from(row[3]);
        let a2 = a1 + b1;
        let b2 = c1 + d1;
        let c2 = a1 - b1;
        let d2 = d1 - c1;
        output[4 * i] = ((a2 + 3) >> 3).low_i16();
        output[4 * i + 1] = ((b2 + 3) >> 3).low_i16();
        output[4 * i + 2] = ((c2 + 3) >> 3).low_i16();
        output[4 * i + 3] = ((d2 + 3) >> 3).low_i16();
    }
}

const COS_PI8_SQRT2_MINUS1: i32 = 20091;
const SIN_PI8_SQRT2: i32 = 35468;

/// The inverse DCT of one 4x4 block of coefficients (raster order), returned as residuals.
pub(crate) fn idct(input: &[i16; 16]) -> [i32; 16] {
    let mut tmp = [0i16; 16];
    // Columns first.
    for i in 0..4 {
        let ip0 = i32::from(input[i]);
        let ip4 = i32::from(input[4 + i]);
        let ip8 = i32::from(input[8 + i]);
        let ip12 = i32::from(input[12 + i]);
        let a1 = ip0 + ip8;
        let b1 = ip0 - ip8;
        let temp1 = (ip4 * SIN_PI8_SQRT2) >> 16;
        let temp2 = ip12 + ((ip12 * COS_PI8_SQRT2_MINUS1) >> 16);
        let c1 = temp1 - temp2;
        let temp1 = ip4 + ((ip4 * COS_PI8_SQRT2_MINUS1) >> 16);
        let temp2 = (ip12 * SIN_PI8_SQRT2) >> 16;
        let d1 = temp1 + temp2;
        tmp[i] = (a1 + d1).low_i16();
        tmp[12 + i] = (a1 - d1).low_i16();
        tmp[4 + i] = (b1 + c1).low_i16();
        tmp[8 + i] = (b1 - c1).low_i16();
    }
    // Then rows, with the final rounding.
    let mut out = [0i32; 16];
    for i in 0..4 {
        let row = &tmp[4 * i..4 * i + 4];
        let x0 = i32::from(row[0]);
        let x1 = i32::from(row[1]);
        let x2 = i32::from(row[2]);
        let x3 = i32::from(row[3]);
        let a1 = x0 + x2;
        let b1 = x0 - x2;
        let temp1 = (x1 * SIN_PI8_SQRT2) >> 16;
        let temp2 = x3 + ((x3 * COS_PI8_SQRT2_MINUS1) >> 16);
        let c1 = temp1 - temp2;
        let temp1 = x1 + ((x1 * COS_PI8_SQRT2_MINUS1) >> 16);
        let temp2 = (x3 * SIN_PI8_SQRT2) >> 16;
        let d1 = temp1 + temp2;
        out[4 * i] = (a1 + d1 + 4) >> 3;
        out[4 * i + 3] = (a1 - d1 + 4) >> 3;
        out[4 * i + 1] = (b1 + c1 + 4) >> 3;
        out[4 * i + 2] = (b1 - c1 + 4) >> 3;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dc_only_block_adds_the_same_residual_everywhere() {
        let mut input = [0i16; 16];
        input[0] = 80;
        let out = idct(&input);
        assert!(out.iter().all(|&v| v == (80 + 4) >> 3), "{out:?}");
    }

    #[test]
    fn a_dc_only_walsh_spreads_the_value_rounded() {
        let mut input = [0i16; 16];
        input[0] = 85;
        let mut out = [0i16; 16];
        walsh(&input, &mut out);
        assert!(out.iter().all(|&v| v == (85 + 3) >> 3), "{out:?}");
    }

    #[test]
    fn a_zero_block_is_zero_residual() {
        assert_eq!(idct(&[0; 16]), [0; 16]);
        let mut out = [1i16; 16];
        walsh(&[0; 16], &mut out);
        assert_eq!(out, [0; 16]);
    }
}
