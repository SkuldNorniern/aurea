//! YUV 4:2:0 to RGBA8, with libwebp's fixed-point colour conversion.

use super::recon::Planes;
use alloc::vec::Vec;

/// `(v * c) >> 8`, the scaled product libwebp's conversion uses.
fn mult_hi(v: i32, c: i32) -> i32 {
    (v * c) >> 8
}

/// Clamps a value scaled by 64 to a byte.
fn clip8(v: i32) -> u8 {
    if v & !((256 << 6) - 1) == 0 {
        (v >> 6) as u8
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

/// The `width` by `height` picture at the top left of the planes, as RGBA8 with opaque alpha.
/// Chroma is repeated over each 2 by 2 block.
pub(crate) fn to_rgba(planes: &Planes, width: usize, height: usize, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let u = planes.u[(y / 2) * planes.uv_stride + x / 2];
            let v = planes.v[(y / 2) * planes.uv_stride + x / 2];
            let [r, g, b] = rgb(planes.y[y * planes.y_stride + x], u, v);
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
}
