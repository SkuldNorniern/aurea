//! Macroblock reconstruction: the intra prediction and residual of one macroblock into the frame
//! planes, with the out-of-frame edge rules of the reference decoder.

use crate::webp::wrap::Low;
use alloc::vec::Vec;

use super::modes::{B_PRED, DC_PRED, MbInfo};
use super::predict;
use super::tokens::{Coeffs, Y2_BLOCK};
use super::transform;
use crate::{Error, filled};

/// The reconstructed frame before loop filtering, at macroblock-aligned size.
pub(crate) struct Planes {
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub y_stride: usize,
    pub uv_stride: usize,
}

impl Planes {
    pub(crate) fn new(mb_cols: usize, mb_rows: usize) -> Result<Self, Error> {
        let y_stride = mb_cols * 16;
        let uv_stride = mb_cols * 8;
        Ok(Self {
            y: filled(y_stride * mb_rows * 16, 0)?,
            u: filled(uv_stride * mb_rows * 8, 0)?,
            v: filled(uv_stride * mb_rows * 8, 0)?,
            y_stride,
            uv_stride,
        })
    }
}

/// Stride of the luma workspace: one column left of the macroblock, sixteen, and four above-right.
const LUMA_STRIDE: usize = 21;
/// Stride of a chroma workspace: one column left of the macroblock and eight.
const CHROMA_STRIDE: usize = 9;

fn add(prediction: u8, residual: i32) -> u8 {
    (i32::from(prediction) + residual).clamp(0, 255).low_u8()
}

/// Reconstructs macroblock `(col, row)` from its header and coefficients. `coeffs` is changed:
/// the Y2 values are written into the luma DC positions.
pub(crate) fn macroblock(
    planes: &mut Planes,
    mb_cols: usize,
    col: usize,
    row: usize,
    info: &MbInfo,
    coeffs: &mut Coeffs,
) {
    luma(planes, mb_cols, col, row, info, coeffs);
    chroma(planes, mb_cols, col, row, info, coeffs, false);
    chroma(planes, mb_cols, col, row, info, coeffs, true);
}

/// The edges of a whole block of `n` pixels at `(col, row)` in `plane`, with the frame's
/// out-of-frame rules: the row above is 127 and the column to the left 129, except that DC
/// prediction takes the other neighbour when there is one.
struct Edges {
    above: [u8; 16],
    left: [u8; 16],
    corner: u8,
    /// The four pixels above and to the right of the block, luma only.
    above_right: [u8; 4],
}

fn edges(
    plane: &[u8],
    stride: usize,
    n: usize,
    col: usize,
    row: usize,
    mb_cols: usize,
    mode: u8,
) -> Edges {
    let x = n * col;
    let y = n * row;
    let mut above = [127u8; 16];
    let mut above_right = [127u8; 4];
    let mut corner = 127u8;
    if row > 0 {
        above[..n].copy_from_slice(&plane[(y - 1) * stride + x..(y - 1) * stride + x + n]);
        corner = if col > 0 {
            plane[(y - 1) * stride + x - 1]
        } else {
            129
        };
        if n == 16 {
            // The rightmost macroblock repeats the last pixel of the row above.
            above_right = if col + 1 < mb_cols {
                let start = (y - 1) * stride + x + 16;
                [
                    plane[start],
                    plane[start + 1],
                    plane[start + 2],
                    plane[start + 3],
                ]
            } else {
                [above[15]; 4]
            };
        }
    }
    let mut left = [129u8; 16];
    if col > 0 {
        for (r, value) in left[..n].iter_mut().enumerate() {
            *value = plane[(y + r) * stride + x - 1];
        }
    } else if mode == DC_PRED && row > 0 {
        left[..n].copy_from_slice(&above[..n]);
    }
    if row == 0 {
        if mode == DC_PRED && col > 0 {
            above[..n].copy_from_slice(&left[..n]);
        } else {
            corner = 127;
        }
        // Keeps the frame's own 127 row for the above-right pixels.
        above_right = [127; 4];
    }
    Edges {
        above,
        left,
        corner,
        above_right,
    }
}

fn luma(
    planes: &mut Planes,
    mb_cols: usize,
    col: usize,
    row: usize,
    info: &MbInfo,
    coeffs: &mut Coeffs,
) {
    let stride = planes.y_stride;
    let edges = edges(&planes.y, stride, 16, col, row, mb_cols, info.y_mode);
    let mut work = [0u8; LUMA_STRIDE * 17];
    work[0] = edges.corner;
    work[1..17].copy_from_slice(&edges.above);
    work[17..21].copy_from_slice(&edges.above_right);
    for r in 0..16 {
        work[(r + 1) * LUMA_STRIDE] = edges.left[r];
    }

    if info.y_mode == B_PRED {
        for block in 0..16 {
            let bx = (block & 3) * 4;
            let by = (block >> 2) * 4;
            let origin = (by + 1) * LUMA_STRIDE + bx + 1;
            let mut above = [0u8; 8];
            above[..4].copy_from_slice(&work[origin - LUMA_STRIDE..origin - LUMA_STRIDE + 4]);
            if block & 3 == 3 {
                // Right-column subblocks use the macroblock's above-right pixels.
                above[4..].copy_from_slice(&edges.above_right);
            } else {
                above[4..]
                    .copy_from_slice(&work[origin - LUMA_STRIDE + 4..origin - LUMA_STRIDE + 8]);
            }
            let corner = work[origin - LUMA_STRIDE - 1];
            let left = [
                work[origin - 1],
                work[origin + LUMA_STRIDE - 1],
                work[origin + 2 * LUMA_STRIDE - 1],
                work[origin + 3 * LUMA_STRIDE - 1],
            ];
            let prediction = predict::subblock(info.b_modes[block], corner, &above, &left);
            for r in 0..4 {
                for c in 0..4 {
                    work[origin + r * LUMA_STRIDE + c] = prediction[r][c];
                }
            }
            add_block(
                &mut work,
                LUMA_STRIDE,
                origin,
                &coeffs[block * 16..block * 16 + 16],
            );
        }
    } else {
        predict::block(
            &mut work[LUMA_STRIDE + 1..],
            LUMA_STRIDE,
            16,
            info.y_mode,
            &edges.above,
            &edges.left,
            edges.corner,
        );
        // The luma DCs come from the Y2 block.
        let mut dc = [0i16; 16];
        transform::walsh(&coeffs[Y2_BLOCK * 16..Y2_BLOCK * 16 + 16], &mut dc);
        for block in 0..16 {
            coeffs[block * 16] = dc[block];
            let origin = ((block >> 2) * 4 + 1) * LUMA_STRIDE + (block & 3) * 4 + 1;
            add_block(
                &mut work,
                LUMA_STRIDE,
                origin,
                &coeffs[block * 16..block * 16 + 16],
            );
        }
    }

    for r in 0..16 {
        let dst = (row * 16 + r) * stride + col * 16;
        planes.y[dst..dst + 16]
            .copy_from_slice(&work[(r + 1) * LUMA_STRIDE + 1..(r + 1) * LUMA_STRIDE + 17]);
    }
}

/// Adds the residual of one 4x4 block to the prediction already in `work` at `origin`.
fn add_block(work: &mut [u8], stride: usize, origin: usize, coeffs: &[i16]) {
    let mut block = [0i16; 16];
    block.copy_from_slice(coeffs);
    let residual = transform::idct(&block);
    for r in 0..4 {
        for c in 0..4 {
            let at = origin + r * stride + c;
            work[at] = add(work[at], residual[r * 4 + c]);
        }
    }
}

fn chroma(
    planes: &mut Planes,
    mb_cols: usize,
    col: usize,
    row: usize,
    info: &MbInfo,
    coeffs: &mut Coeffs,
    v: bool,
) {
    let stride = planes.uv_stride;
    let plane = if v { &mut planes.v } else { &mut planes.u };
    let edges = edges(plane, stride, 8, col, row, mb_cols, info.uv_mode);
    let mut work = [0u8; CHROMA_STRIDE * 9];
    work[0] = edges.corner;
    work[1..9].copy_from_slice(&edges.above[..8]);
    for r in 0..8 {
        work[(r + 1) * CHROMA_STRIDE] = edges.left[r];
    }
    predict::block(
        &mut work[CHROMA_STRIDE + 1..],
        CHROMA_STRIDE,
        8,
        info.uv_mode,
        &edges.above[..8],
        &edges.left[..8],
        edges.corner,
    );
    let first_block = if v { 20 } else { 16 };
    for block in 0..4 {
        let origin = ((block >> 1) * 4 + 1) * CHROMA_STRIDE + (block & 1) * 4 + 1;
        let index = first_block + block;
        add_block(
            &mut work,
            CHROMA_STRIDE,
            origin,
            &coeffs[index * 16..index * 16 + 16],
        );
    }
    for r in 0..8 {
        let dst = (row * 8 + r) * stride + col * 8;
        plane[dst..dst + 8]
            .copy_from_slice(&work[(r + 1) * CHROMA_STRIDE + 1..(r + 1) * CHROMA_STRIDE + 9]);
    }
}
