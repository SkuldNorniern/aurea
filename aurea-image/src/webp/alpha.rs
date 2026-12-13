//! The ALPH chunk: the alpha plane of a lossy WebP image, raw or VP8L-compressed, with one of
//! four spatial filters undone (WebP container specification, alpha section).

use super::lossless;
use crate::Error;
use crate::webp::wrap::Low;
use alloc::vec::Vec;

/// Reads the ALPH payload and writes its alpha values into the fourth byte of each RGBA pixel of
/// `pixels`, a `width` by `height` picture.
pub(crate) fn apply(
    chunk: &[u8],
    width: usize,
    height: usize,
    pixels: &mut [u8],
) -> Result<(), Error> {
    let (&header, data) = chunk.split_first().ok_or(Error::Damaged)?;
    let compression = header & 3;
    let filter = (header >> 2) & 3;
    let pre_processing = (header >> 4) & 3;
    let reserved = header >> 6;
    if compression > 1 || pre_processing > 1 || reserved != 0 {
        return Err(Error::Damaged);
    }
    let mut alpha = if compression == 0 {
        if data.len() < width * height {
            return Err(Error::Damaged);
        }
        let mut plane = Vec::new();
        plane
            .try_reserve_exact(width * height)
            .map_err(|_| Error::TooLarge)?;
        plane.extend_from_slice(&data[..width * height]);
        plane
    } else {
        lossless::decode_green(data, width, height)?
    };
    unfilter(&mut alpha, width, height, filter);
    for (pixel, &a) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(alpha.iter()) {
        pixel[3] = a;
    }
    Ok(())
}

/// Undoes the spatial filter in place. Row 0 is always predicted from its left neighbour, the
/// first pixel of each later row from the pixel above it, as the reference decoder does.
fn unfilter(alpha: &mut [u8], width: usize, height: usize, filter: u8) {
    if filter == 0 {
        return;
    }
    for y in 0..height {
        let (done, rest) = alpha.split_at_mut(y * width);
        let row = &mut rest[..width];
        let prev = if y == 0 {
            None
        } else {
            Some(&done[(y - 1) * width..])
        };
        match (filter, prev) {
            (1, _) | (2, None) | (3, None) => horizontal(row, prev.map(|p| p[0])),
            (2, Some(prev)) => {
                for (value, &above) in row.iter_mut().zip(prev) {
                    *value = value.wrapping_add(above);
                }
            }
            (_, Some(prev)) => gradient(row, prev),
            _ => {}
        }
    }
}

/// Each value is its residual plus the value to its left; the first is predicted from `first`.
fn horizontal(row: &mut [u8], first: Option<u8>) {
    let mut pred = first.unwrap_or(0);
    for value in row.iter_mut() {
        *value = value.wrapping_add(pred);
        pred = *value;
    }
}

/// Each value is its residual plus the gradient prediction `left + above - above_left`, clamped.
fn gradient(row: &mut [u8], prev: &[u8]) {
    let mut top_left = i32::from(prev[0]);
    let mut left = i32::from(prev[0]);
    for (value, &top) in row.iter_mut().zip(prev) {
        let top = i32::from(top);
        let predicted = (left + top - top_left).clamp(0, 255);
        left = (i32::from(*value) + predicted) & 0xFF;
        top_left = top;
        *value = left.low_u8();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn horizontal_filter_predicts_from_the_left_and_the_row_above() {
        // Row 0 starts from 0; row 1 starts from the pixel above.
        let mut alpha = [10u8, 1, 1, 5, 2, 2];
        unfilter(&mut alpha, 3, 2, 1);
        assert_eq!(alpha, [10, 11, 12, 15, 17, 19]);
    }

    #[test]
    fn vertical_filter_adds_the_row_above() {
        // Row 0 is horizontal from 0: residuals 4, 0, 0 give 4, 4, 4. Row 1 adds the row above.
        let mut alpha = [4u8, 0, 0, 1, 2, 3];
        unfilter(&mut alpha, 3, 2, 2);
        assert_eq!(alpha, [4, 4, 4, 5, 6, 7]);
    }

    #[test]
    fn gradient_filter_clamps_its_prediction() {
        let mut alpha = [200u8, 0, 0, 0, 0, 0];
        unfilter(&mut alpha, 3, 2, 3);
        assert_eq!(&alpha[..3], &[200, 200, 200]);
        // Row 1 starts from the pixel above (200), then 200 + 0 - 200 = 0 predicted at column 1.
        assert_eq!(alpha[3], 200);
    }

    #[test]
    fn raw_alpha_is_copied_into_the_pixels() {
        let chunk = [0u8, 1, 2, 3, 4, 5, 6];
        let mut pixels = [0u8; 2 * 3 * 4];
        apply(&chunk, 3, 2, &mut pixels).expect("applies");
        let alphas: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        assert_eq!(alphas, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_short_raw_alpha_plane_is_damaged() {
        let mut pixels = [0u8; 2 * 3 * 4];
        assert_eq!(apply(&[0, 1, 2], 3, 2, &mut pixels), Err(Error::Damaged));
    }
}
