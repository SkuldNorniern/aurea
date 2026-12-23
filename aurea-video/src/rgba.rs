//! YUV 4:2:0 to RGBA8: chroma upsampled between its samples (bilinear, weights 9-3-3-1) and the
//! BT.601 conversion, in the integer steps of libwebp.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use crate::Error;
use crate::frame::Planes;
use alloc::vec;
use alloc::vec::Vec;

/// The `width` by `height` picture at the top left of the planes, as RGBA8 with opaque alpha.
pub(crate) fn convert(
    planes: &Planes,
    width: usize,
    height: usize,
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    let len = width * height * 4;
    out.truncate(len);
    out.try_reserve_exact(len - out.len())
        .map_err(|_| Error::TooLarge)?;
    out.resize(len, 0);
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
            *pixel = rgb(*y, *u, *v);
        }
    }
    Ok(())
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

/// The colour of one sample.
#[inline(always)]
fn rgb(y: u8, u: u8, v: u8) -> [u8; 4] {
    let scaled = |value: u8, by: i32| (i32::from(value) * by) >> 8;
    let byte = |value: i32| (value >> 6).clamp(0, 255) as u8;
    let y = scaled(y, 19077);
    [
        byte(y + scaled(v, 26149) - 14234),
        byte(y - scaled(u, 6419) - scaled(v, 13320) + 8708),
        byte(y + scaled(u, 33050) - 17685),
        255,
    ]
}
