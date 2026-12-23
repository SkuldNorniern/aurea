//! Turns and mirrors RGBA8 pixels.

use crate::{Error, filled};
use alloc::vec::Vec;

/// Width and height in pixels.
type Size = (usize, usize);

/// Turns `pixels` by quarter turns to the left, and gives the new size.
pub(crate) fn turned(
    pixels: &mut Vec<u8>,
    (width, height): Size,
    turns: u8,
) -> Result<Size, Error> {
    match turns & 3 {
        0 => return Ok((width, height)),
        2 => {
            pixels.as_chunks_mut::<4>().0.reverse();
            return Ok((width, height));
        }
        _ => {}
    }
    let mut turned = filled(pixels.len(), 0)?;
    let from = pixels.as_chunks::<4>().0;
    let to = turned.as_chunks_mut::<4>().0;
    for (y, row) in to.chunks_exact_mut(height).enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            *pixel = if turns & 3 == 1 {
                from[x * width + width - 1 - y]
            } else {
                from[(height - 1 - x) * width + y]
            };
        }
    }
    *pixels = turned;
    Ok((height, width))
}

/// Left and right change places if `across`, else top and bottom.
pub(crate) fn mirror(pixels: &mut [u8], (width, height): Size, across: bool) {
    if across {
        for row in pixels.as_chunks_mut::<4>().0.chunks_exact_mut(width) {
            row.reverse();
        }
        return;
    }
    let (top, bottom) = pixels.split_at_mut(height / 2 * width * 4);
    let bottom = bottom.rchunks_exact_mut(width * 4);
    for (above, below) in top.chunks_exact_mut(width * 4).zip(bottom) {
        above.swap_with_slice(below);
    }
}
