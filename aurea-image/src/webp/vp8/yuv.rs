//! YUV 4:2:0 to RGBA8: libwebp's "fancy" chroma upsampling (bilinear, 9-3-3-1 weights, computed in
//! the same integer steps as libwebp) and its fixed-point colour conversion.

use super::recon::Planes;
use crate::Error;
use crate::webp::wrap::Low;
use alloc::vec;
use alloc::vec::Vec;

/// `(v * c) >> 8`, the scaled product libwebp's conversion uses.
fn mult_hi(v: i32, c: i32) -> i32 {
    (v * c) >> 8
}

/// Clamps a value scaled by 64 to a byte.
fn clip8(v: i32) -> u8 {
    if v & !((256 << 6) - 1) == 0 {
        (v >> 6).low_u8()
    } else if v < 0 {
        0
    } else {
        255
    }
}

/// The RGB colour of one YUV sample.
pub(crate) fn rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let (y, u, v) = (i32::from(y), i32::from(u), i32::from(v));
    let base = mult_hi(y, 19077);
    [
        clip8(base + mult_hi(v, 26149) - 14234),
        clip8(base - mult_hi(u, 6419) - mult_hi(v, 13320) + 8708),
        clip8(base + mult_hi(u, 33050) - 17685),
    ]
}

/// One luma row of `w` samples between chroma rows `a` (above) and `b` (below), upsampled
/// horizontally and vertically. `top` selects the output row nearer `a`.
fn upsample_row(a: &[u8], b: &[u8], w: usize, top: bool, out: &mut [u8]) {
    let at = |v: u8| i32::from(v);
    // averages of bytes, so bytes
    out[0] = if top {
        (3 * at(a[0]) + at(b[0]) + 2) >> 2
    } else {
        (3 * at(b[0]) + at(a[0]) + 2) >> 2
    }
    .low_u8();
    let last = (w - 1) >> 1;
    for j in 1..=last {
        let tl = at(a[j - 1]);
        let t = at(a[j]);
        let l = at(b[j - 1]);
        let uv = at(b[j]);
        let diag12 = (tl + 3 * t + 3 * l + uv + 8) >> 3;
        let diag03 = (3 * tl + t + l + 3 * uv + 8) >> 3;
        if top {
            out[2 * j - 1] = ((diag12 + tl) >> 1).low_u8();
            out[2 * j] = ((diag03 + t) >> 1).low_u8();
        } else {
            out[2 * j - 1] = ((diag03 + l) >> 1).low_u8();
            out[2 * j] = ((diag12 + uv) >> 1).low_u8();
        }
    }
    if w.is_multiple_of(2) {
        let c = last;
        out[w - 1] = if top {
            (3 * at(a[c]) + at(b[c]) + 2) >> 2
        } else {
            (3 * at(b[c]) + at(a[c]) + 2) >> 2
        }
        .low_u8();
    }
}

/// The `width` by `height` picture at the top left of the planes, as RGBA8 with opaque alpha.
pub(crate) fn to_rgba(
    planes: &Planes,
    width: usize,
    height: usize,
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    out.clear();
    out.try_reserve_exact(width * height * 4)
        .map_err(|_| Error::TooLarge)?;
    let uvs = planes.uv_stride;
    let chroma_rows = height.div_ceil(2);
    let mut u_row = vec![0u8; width];
    let mut v_row = vec![0u8; width];
    for y in 0..height {
        // Even rows lie above chroma row `y / 2` (below row `y / 2 - 1`); odd rows lie below
        // chroma row `(y - 1) / 2`, which is the top row of their pair.
        let (k, top) = if y == 0 {
            (0, true)
        } else if y % 2 == 1 {
            (y.div_ceil(2), true)
        } else {
            (y / 2, false)
        };
        let (a_row, b_row) = if y == 0 {
            (0, 0)
        } else if top {
            (k - 1, k.min(chroma_rows - 1))
        } else {
            (k - 1, k)
        };
        let span = width.div_ceil(2);
        let (ua, ub) = (
            &planes.u[a_row * uvs..a_row * uvs + span],
            &planes.u[b_row * uvs..b_row * uvs + span],
        );
        let (va, vb) = (
            &planes.v[a_row * uvs..a_row * uvs + span],
            &planes.v[b_row * uvs..b_row * uvs + span],
        );
        upsample_row(ua, ub, width, top, &mut u_row);
        upsample_row(va, vb, width, top, &mut v_row);
        for x in 0..width {
            let [r, g, b] = rgb(planes.y[y * planes.y_stride + x], u_row[x], v_row[x]);
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Ok(())
}
