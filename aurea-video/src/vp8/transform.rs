//! The inverse Walsh-Hadamard transform of the Y2 block and the inverse DCT of each 4x4 block
//! (RFC 6386 section 14). Intermediate values wrap at 16 bits, as in the reference decoder.
#![allow(clippy::cast_possible_truncation)]

/// Inverts the Y2 block: 16 coefficients in, the 16 luma DC values out, in raster order.
pub(super) fn walsh(input: &[i16; 16]) -> [i16; 16] {
    let pass = |i: [i32; 4]| {
        let (a, b, c, d) = (i[0] + i[3], i[1] + i[2], i[1] - i[2], i[0] - i[3]);
        [a + b, c + d, a - b, d - c]
    };
    let mut rows = [[0; 4]; 4];
    for column in 0..4 {
        let out = pass([0, 4, 8, 12].map(|row| i32::from(input[row + column])));
        for (row, value) in rows.iter_mut().zip(out) {
            row[column] = i32::from(value as i16);
        }
    }
    let mut out = [0; 16];
    for (out, row) in out.as_chunks_mut::<4>().0.iter_mut().zip(rows) {
        *out = pass(row).map(|value| ((value + 3) >> 3) as i16);
    }
    out
}

/// `sqrt(2) * cos(pi / 8) - 1` and `sqrt(2) * sin(pi / 8)`, in 16 bits after the point.
const COS: i32 = 20091;
const SIN: i32 = 35468;

#[inline(always)]
fn dct_pass(i: [i32; 4]) -> [i32; 4] {
    let (a, b) = (i[0] + i[2], i[0] - i[2]);
    let c = ((i[1] * SIN) >> 16) - (i[3] + ((i[3] * COS) >> 16));
    let d = i[1] + ((i[1] * COS) >> 16) + ((i[3] * SIN) >> 16);
    [a + d, b + c, b - c, a - d]
}

/// Adds the inverse DCT of `coeffs` to the 4x4 block at `at` in `plane`. `end` is where its tokens
/// end, 0 when it has none.
pub(super) fn add(plane: &mut [u8], stride: usize, at: usize, coeffs: &[i16; 16], end: u8) {
    match end {
        0 => {}
        1 => {
            let dc = (i32::from(coeffs[0]) + 4) >> 3;
            add_rows(plane, stride, at, [[dc; 4]; 4]);
        }
        _ => add_rows(plane, stride, at, idct(coeffs)),
    }
}

fn idct(coeffs: &[i16; 16]) -> [[i32; 4]; 4] {
    let mut rows = [[0; 4]; 4];
    for column in 0..4 {
        let [a, b, c, d] = [column, column + 4, column + 8, column + 12];
        let [a, b, c, d] = [coeffs[a], coeffs[b], coeffs[c], coeffs[d]];
        let out = dct_pass([a.into(), b.into(), c.into(), d.into()]);
        for (row, value) in rows.iter_mut().zip(out) {
            row[column] = i32::from(value as i16);
        }
    }
    for row in &mut rows {
        let [a, b, c, d] = dct_pass(*row);
        *row = [(a + 4) >> 3, (b + 4) >> 3, (c + 4) >> 3, (d + 4) >> 3];
    }
    rows
}

#[allow(clippy::cast_sign_loss)]
fn add_rows(plane: &mut [u8], stride: usize, at: usize, residual: [[i32; 4]; 4]) {
    for (line, residual) in plane[at..].chunks_mut(stride).zip(residual) {
        for (sample, residual) in line.iter_mut().zip(residual) {
            *sample = (i32::from(*sample) + residual).clamp(0, 255) as u8;
        }
    }
}
