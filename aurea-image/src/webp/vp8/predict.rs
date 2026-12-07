//! Intra prediction from the reconstructed neighbours (RFC 6386 section 12). Each function gets
//! its edge pixels already set by the caller, out-of-frame edges included.

use super::modes::{DC_PRED, H_PRED, TM_PRED, V_PRED};
use crate::webp::wrap::Low;

/// The luma or chroma whole-block predictor `mode` over an `n` by `n` block at `out[0]`,
/// stride `stride`. `above` holds the `n` pixels above, `left` the `n` to the left, `corner` the
/// pixel above and to the left.
pub(crate) fn block(
    out: &mut [u8],
    stride: usize,
    n: usize,
    mode: u8,
    above: &[u8],
    left: &[u8],
    corner: u8,
) {
    match mode {
        DC_PRED => {
            let sum: u32 = above[..n]
                .iter()
                .chain(&left[..n])
                .map(|&v| u32::from(v))
                .sum();
            let shift = if n == 16 { 5 } else { 4 };
            let dc = ((sum + (1 << (shift - 1))) >> shift).low_u8();
            for r in 0..n {
                out[r * stride..r * stride + n].fill(dc);
            }
        }
        V_PRED => {
            for r in 0..n {
                out[r * stride..r * stride + n].copy_from_slice(&above[..n]);
            }
        }
        H_PRED => {
            for r in 0..n {
                out[r * stride..r * stride + n].fill(left[r]);
            }
        }
        TM_PRED => {
            for r in 0..n {
                for c in 0..n {
                    out[r * stride + c] =
                        clamp255(i32::from(left[r]) + i32::from(above[c]) - i32::from(corner));
                }
            }
        }
        _ => {}
    }
}

fn clamp255(v: i32) -> u8 {
    v.clamp(0, 255).low_u8()
}

/// A 4x4 subblock predictor (section 12.3). `above` holds the eight pixels above the subblock,
/// the last four being the above-right ones.
pub(crate) fn subblock(mode: u8, corner: u8, above: &[u8; 8], left: &[u8; 4]) -> [[u8; 4]; 4] {
    // Name the edges as the reference decoder does: `a[k]` is above[k-1] with a[0] the corner;
    // `lf[0]` is the corner and `lf[1 + r]` is left[r].
    let a = [
        i32::from(corner),
        i32::from(above[0]),
        i32::from(above[1]),
        i32::from(above[2]),
        i32::from(above[3]),
        i32::from(above[4]),
        i32::from(above[5]),
        i32::from(above[6]),
        i32::from(above[7]),
    ];
    let c = i32::from(corner);
    let l = [
        i32::from(left[0]),
        i32::from(left[1]),
        i32::from(left[2]),
        i32::from(left[3]),
    ];
    let avg2 = |x: i32, y: i32| ((x + y + 1) >> 1).low_u8();
    let avg3 = |x: i32, y: i32, z: i32| ((x + 2 * y + z + 2) >> 2).low_u8();
    let mut out = [[0u8; 4]; 4];
    match mode {
        0 => {
            // B_DC_PRED
            let sum: i32 = (0..4).map(|k| a[k + 1] + l[k]).sum();
            out = [[((sum + 4) >> 3).low_u8(); 4]; 4];
        }
        1 => {
            // B_TM_PRED
            for r in 0..4 {
                for col in 0..4 {
                    out[r][col] = clamp255(l[r] + a[col + 1] - c);
                }
            }
        }
        2 => {
            // B_VE_PRED: each column smoothed over its neighbours.
            let row = [
                avg3(a[0], a[1], a[2]),
                avg3(a[1], a[2], a[3]),
                avg3(a[2], a[3], a[4]),
                avg3(a[3], a[4], a[5]),
            ];
            out = [row; 4];
        }
        3 => {
            // B_HE_PRED: each row smoothed over its neighbours, the last one twice.
            let lf = [c, l[0], l[1], l[2], l[3]];
            out[0] = [avg3(c, l[0], l[1]); 4];
            out[1] = [avg3(lf[1], lf[2], lf[3]); 4];
            out[2] = [avg3(lf[2], lf[3], lf[4]); 4];
            out[3] = [avg3(lf[3], lf[4], lf[4]); 4];
        }
        4 => {
            // B_LD_PRED: along down-left diagonals.
            let v = [
                avg3(a[1], a[2], a[3]),
                avg3(a[2], a[3], a[4]),
                avg3(a[3], a[4], a[5]),
                avg3(a[4], a[5], a[6]),
                avg3(a[5], a[6], a[7]),
                avg3(a[6], a[7], a[8]),
                ((a[7] + 3 * a[8] + 2) >> 2).low_u8(),
            ];
            for (r, row) in out.iter_mut().enumerate() {
                row.copy_from_slice(&v[r..r + 4]);
            }
        }
        5 => {
            // B_RD_PRED: along down-right diagonals from the bottom-left to the top-right.
            let e = [l[3], l[2], l[1], l[0], c, a[1], a[2], a[3], a[4]];
            for (r, row) in out.iter_mut().enumerate() {
                for (col, px) in row.iter_mut().enumerate() {
                    let i = 4 - r + col;
                    *px = avg3(e[i - 1], e[i], e[i + 1]);
                }
            }
        }
        6 => {
            // B_VR_PRED
            let p0 = avg2(a[0], a[1]);
            let p1 = avg2(a[1], a[2]);
            let p2 = avg2(a[2], a[3]);
            let p3 = avg2(a[3], a[4]);
            let p4 = avg3(l[0], c, a[1]);
            let p5 = avg3(c, a[1], a[2]);
            let p6 = avg3(a[1], a[2], a[3]);
            let p7 = avg3(a[2], a[3], a[4]);
            let p8 = avg3(l[1], l[0], c);
            let p9 = avg3(l[2], l[1], l[0]);
            out[0] = [p0, p1, p2, p3];
            out[1] = [p4, p5, p6, p7];
            out[2] = [p8, p0, p1, p2];
            out[3] = [p9, p4, p5, p6];
        }
        7 => {
            // B_VL_PRED
            let p0 = avg2(a[1], a[2]);
            let p1 = avg2(a[2], a[3]);
            let p2 = avg2(a[3], a[4]);
            let p3 = avg2(a[4], a[5]);
            let p4 = avg3(a[1], a[2], a[3]);
            let p5 = avg3(a[2], a[3], a[4]);
            let p6 = avg3(a[3], a[4], a[5]);
            let p7 = avg3(a[4], a[5], a[6]);
            let p8 = avg3(a[5], a[6], a[7]);
            let p9 = avg3(a[6], a[7], a[8]);
            out[0] = [p0, p1, p2, p3];
            out[1] = [p4, p5, p6, p7];
            out[2] = [p1, p2, p3, p8];
            out[3] = [p5, p6, p7, p9];
        }
        8 => {
            // B_HD_PRED
            let p0 = avg2(l[0], c);
            let p1 = avg3(l[0], c, a[1]);
            let p2 = avg3(c, a[1], a[2]);
            let p3 = avg3(a[1], a[2], a[3]);
            let p4 = avg2(l[1], l[0]);
            let p5 = avg3(l[1], l[0], c);
            let p6 = avg2(l[2], l[1]);
            let p7 = avg3(l[2], l[1], l[0]);
            let p8 = avg2(l[3], l[2]);
            let p9 = avg3(l[3], l[2], l[1]);
            out[0] = [p0, p1, p2, p3];
            out[1] = [p4, p5, p0, p1];
            out[2] = [p6, p7, p4, p5];
            out[3] = [p8, p9, p6, p7];
        }
        _ => {
            // B_HU_PRED
            let p0 = avg2(l[0], l[1]);
            let p1 = avg3(l[0], l[1], l[2]);
            let p2 = avg2(l[1], l[2]);
            let p3 = avg3(l[1], l[2], l[3]);
            let p4 = avg2(l[2], l[3]);
            let p5 = avg3(l[2], l[3], l[3]);
            let p6 = l[3].low_u8();
            out[0] = [p0, p1, p2, p3];
            out[1] = [p2, p3, p4, p5];
            out[2] = [p4, p5, p6, p6];
            out[3] = [p6, p6, p6, p6];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_of_the_frame_corner_is_128() {
        // Out-of-frame edges: 127 above and 129 to the left, both included in the average.
        let mut out = [0u8; 16 * 16];
        let above = [127u8; 16];
        let left = [129u8; 16];
        block(&mut out, 16, 16, DC_PRED, &above, &left, 127);
        assert!(out.iter().all(|&v| v == 128));
    }

    #[test]
    fn true_motion_clamps() {
        let mut out = [0u8; 16];
        block(
            &mut out,
            4,
            4,
            TM_PRED,
            &[250, 250, 250, 250],
            &[10, 10, 10, 10],
            20,
        );
        assert_eq!(out[0], 240);
        block(&mut out, 4, 4, TM_PRED, &[0, 0, 0, 0], &[0, 0, 0, 0], 200);
        assert_eq!(out[0], 0);
    }

    #[test]
    fn a_flat_neighbourhood_predicts_flat_in_every_subblock_mode() {
        for mode in 0..10 {
            let out = subblock(mode, 90, &[90; 8], &[90; 4]);
            assert!(
                out.iter().all(|row| row.iter().all(|&v| v == 90)),
                "mode {mode}: {out:?}"
            );
        }
    }

    #[test]
    fn vertical_subblock_smooths_its_columns() {
        // Above: corner 0, then 10, 20, 30, 40: column 0 averages 0, 10, 20.
        let out = subblock(2, 0, &[10, 20, 30, 40, 40, 40, 40, 40], &[0; 4]);
        assert_eq!(out[0][0], (2 * 10 + 20 + 2) >> 2);
        assert_eq!(out[3][0], out[0][0]);
    }
}
