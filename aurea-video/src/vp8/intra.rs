//! Intra prediction from the reconstructed neighbours (RFC 6386 section 12), with the reference
//! decoder's rules at the picture's edges: the row above it is 127 and the column to its left 129.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::modes::{B_PRED, DC_PRED, H_PRED, MbInfo, V_PRED};
use super::tokens::Coeffs;
use super::transform;
use crate::frame::Planes;

/// Predicts macroblock `(col, row)` from its neighbours. The residuals of `B_PRED` subblocks are
/// added too, since each is predicted from the ones before it.
pub(super) fn macroblock(
    planes: &mut Planes,
    (col, row): (usize, usize),
    info: &MbInfo,
    coeffs: &Coeffs,
) {
    let edges = Edges::<16>::new(&planes.y, planes.y_stride, (col, row));
    if info.y_mode == B_PRED {
        subblocks(planes, (col, row), &edges, info, coeffs);
    } else {
        edges.predict(&mut planes.y, planes.y_stride, info.y_mode);
    }
    for plane in [&mut planes.u, &mut planes.v] {
        let edges = Edges::<8>::new(plane, planes.uv_stride, (col, row));
        edges.predict(plane, planes.uv_stride, info.uv_mode);
    }
}

/// The samples around a block of `N` by `N`.
struct Edges<const N: usize> {
    /// Where the block starts in its plane.
    at: usize,
    above: [u8; N],
    left: [u8; N],
    corner: u8,
    has_above: bool,
    has_left: bool,
}

impl<const N: usize> Edges<N> {
    fn new(plane: &[u8], stride: usize, (col, row): (usize, usize)) -> Self {
        let at = row * N * stride + col * N;
        let (has_above, has_left) = (row > 0, col > 0);
        let mut above = [127; N];
        if has_above {
            above.copy_from_slice(&plane[at - stride..at - stride + N]);
        }
        let mut left = [129; N];
        if has_left {
            for (r, sample) in left.iter_mut().enumerate() {
                *sample = plane[at + r * stride - 1];
            }
        }
        let corner = match (has_above, has_left) {
            (false, _) => 127,
            (true, false) => 129,
            (true, true) => plane[at - stride - 1],
        };
        Self {
            at,
            above,
            left,
            corner,
            has_above,
            has_left,
        }
    }

    /// The average of the neighbours inside the picture.
    fn dc(&self) -> u8 {
        let sum = |samples: &[u8; N]| samples.iter().map(|&s| u32::from(s)).sum::<u32>();
        let n = N as u32;
        let average = match (self.has_above, self.has_left) {
            (true, true) => (sum(&self.above) + sum(&self.left) + n) / (2 * n),
            (true, false) => (sum(&self.above) + n / 2) / n,
            (false, true) => (sum(&self.left) + n / 2) / n,
            (false, false) => 128,
        };
        average as u8
    }

    fn predict(&self, plane: &mut [u8], stride: usize, mode: u8) {
        let dc = if mode == DC_PRED { self.dc() } else { 0 };
        let corner = i16::from(self.corner);
        for (line, left) in plane[self.at..].chunks_mut(stride).zip(self.left) {
            let line = &mut line[..N];
            match mode {
                DC_PRED => line.fill(dc),
                V_PRED => line.copy_from_slice(&self.above),
                H_PRED => line.fill(left),
                _ => {
                    let slope = i16::from(left) - corner;
                    for (sample, above) in line.iter_mut().zip(self.above) {
                        *sample = (i16::from(above) + slope).clamp(0, 255) as u8;
                    }
                }
            }
        }
    }
}

/// The four samples above and to the right of a macroblock, which all its right-hand subblocks
/// share.
fn above_right(planes: &Planes, (col, row): (usize, usize)) -> [u8; 4] {
    let stride = planes.y_stride;
    if row == 0 {
        return [127; 4];
    }
    let start = (row * 16 - 1) * stride + col * 16 + 16;
    if (col + 1) * 16 < stride {
        [0, 1, 2, 3].map(|i| planes.y[start + i])
    } else {
        // the last macroblock of a row repeats the sample above its corner
        [planes.y[start - 1]; 4]
    }
}

fn subblocks(
    planes: &mut Planes,
    place: (usize, usize),
    edges: &Edges<16>,
    info: &MbInfo,
    coeffs: &Coeffs,
) {
    let stride = planes.y_stride;
    let far = above_right(planes, place);
    // the corner, the row above, and the samples to its right
    let mut top = [0; 21];
    top[0] = edges.corner;
    top[1..17].copy_from_slice(&edges.above);
    top[17..].copy_from_slice(&far);
    for (block, mode) in info.b_modes.into_iter().enumerate() {
        let (x, y) = (block % 4 * 4, block / 4 * 4);
        let at = edges.at + y * stride + x;
        let plane = &mut planes.y;
        let mut above = [0; 8];
        if y == 0 {
            above.copy_from_slice(&top[x + 1..x + 9]);
        } else if x < 12 {
            above.copy_from_slice(&plane[at - stride..at - stride + 8]);
        } else {
            above[..4].copy_from_slice(&plane[at - stride..at - stride + 4]);
            above[4..].copy_from_slice(&far);
        }
        let left = if x == 0 {
            [0, 1, 2, 3].map(|r| edges.left[y + r])
        } else {
            [0, 1, 2, 3].map(|r| plane[at + r * stride - 1])
        };
        let corner = match (x, y) {
            (_, 0) => top[x],
            (0, _) => edges.left[y - 1],
            _ => plane[at - stride - 1],
        };
        let samples = subblock(mode, corner, &above, &left);
        for (line, samples) in plane[at..].chunks_mut(stride).zip(samples) {
            line[..4].copy_from_slice(&samples);
        }
        let (coeffs, end) = (coeffs.blocks[block], coeffs.ends[block]);
        transform::add(plane, stride, at, &[coeffs], [end]);
    }
}

fn clamp255(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// A 4x4 subblock predictor (section 12.3). `above` holds the eight pixels above the subblock,
/// the last four being the above-right ones.
fn subblock(mode: u8, corner: u8, above: &[u8; 8], left: &[u8; 4]) -> [[u8; 4]; 4] {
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
    let avg2 = |x: i32, y: i32| ((x + y + 1) >> 1) as u8;
    let avg3 = |x: i32, y: i32, z: i32| ((x + 2 * y + z + 2) >> 2) as u8;
    let mut out = [[0u8; 4]; 4];
    match mode {
        0 => {
            // B_DC_PRED
            let sum: i32 = (0..4).map(|k| a[k + 1] + l[k]).sum();
            out = [[((sum + 4) >> 3) as u8; 4]; 4];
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
                ((a[7] + 3 * a[8] + 2) >> 2) as u8,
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
            let p6 = l[3] as u8;
            out[0] = [p0, p1, p2, p3];
            out[1] = [p2, p3, p4, p5];
            out[2] = [p4, p5, p6, p6];
            out[3] = [p6, p6, p6, p6];
        }
    }
    out
}
