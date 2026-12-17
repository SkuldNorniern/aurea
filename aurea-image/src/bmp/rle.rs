//! BI_RLE8 and BI_RLE4: runs, escapes, deltas and absolute runs, drawn bottom row first.

use crate::Error;

/// Writes the palette colour of `index` at column `x` of line `line` (counted from the bottom).
/// Anything outside the bitmap is clipped.
fn put(out: &mut [u8], width: usize, height: usize, x: usize, line: usize, colour: [u8; 4]) {
    if x < width && line < height {
        let at = ((height - 1 - line) * width + x) * 4;
        if let Some(pixel) = out.get_mut(at..at + 4) {
            pixel.copy_from_slice(&colour);
        }
    }
}

/// Decodes `src` into `out`, which holds `width * height` transparent RGBA pixels top row first.
/// Pixels the stream skips stay transparent. A stream that ends without an end-of-bitmap code is
/// accepted; one cut in the middle of a code is damaged.
pub(super) fn decode(
    src: &[u8],
    four_bit: bool,
    palette: &[[u8; 4]; 256],
    width: usize,
    height: usize,
    out: &mut [u8],
) -> Result<(), Error> {
    let (mut at, mut x, mut line) = (0_usize, 0_usize, 0_usize);
    while at < src.len() && line < height {
        let count = usize::from(src[at]);
        let value = *src.get(at + 1).ok_or(Error::Damaged)?;
        at += 2;
        if count > 0 {
            for i in 0..count {
                let index = match (four_bit, i % 2) {
                    (false, _) => value,
                    (true, 0) => value >> 4,
                    (true, _) => value & 15,
                };
                put(out, width, height, x + i, line, palette[usize::from(index)]);
            }
            x += count;
            continue;
        }
        match value {
            0 => {
                x = 0;
                line += 1;
            }
            1 => return Ok(()),
            2 => {
                let dx = *src.get(at).ok_or(Error::Damaged)?;
                let dy = *src.get(at + 1).ok_or(Error::Damaged)?;
                at += 2;
                x += usize::from(dx);
                line += usize::from(dy);
            }
            _ => {
                let pixels = usize::from(value);
                let bytes = if four_bit { pixels.div_ceil(2) } else { pixels };
                let run = src.get(at..at + bytes).ok_or(Error::Damaged)?;
                for i in 0..pixels {
                    let index = if four_bit {
                        let byte = run[i / 2];
                        if i % 2 == 0 { byte >> 4 } else { byte & 15 }
                    } else {
                        run[i]
                    };
                    put(out, width, height, x + i, line, palette[usize::from(index)]);
                }
                x += pixels;
                // runs are padded to a 16-bit boundary
                at += bytes + (bytes & 1);
            }
        }
    }
    Ok(())
}
