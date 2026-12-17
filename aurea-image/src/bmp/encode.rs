//! BMP output: 32-bit BI_BITFIELDS behind a V4 header with an alpha mask, rows bottom first.

use crate::{Error, Image};
use alloc::vec::Vec;

const FILE_HEADER: usize = 14;
const V4_HEADER: usize = 108;
const BITS_OFFSET: usize = FILE_HEADER + V4_HEADER;
// "sRGB" as LCS_sRGB
const SRGB: u32 = 0x7352_4742;

/// Encodes `image` as a BMP file. See [`encode_bmp`](crate::encode_bmp).
pub fn encode(image: &Image) -> Result<Vec<u8>, Error> {
    if image.width == 0 || image.height == 0 {
        return Err(Error::Damaged);
    }
    let width = usize::try_from(image.width).map_err(|_| Error::TooLarge)?;
    let height = usize::try_from(image.height).map_err(|_| Error::TooLarge)?;
    let row = width.checked_mul(4).ok_or(Error::TooLarge)?;
    let len = row.checked_mul(height).ok_or(Error::TooLarge)?;
    if image.pixels.len() != len {
        return Err(Error::Damaged);
    }
    // the height is signed in the header and the whole file must fit a 32-bit size
    let height_field = i32::try_from(image.height).map_err(|_| Error::TooLarge)?;
    let width_field = i32::try_from(image.width).map_err(|_| Error::TooLarge)?;
    let total = BITS_OFFSET.checked_add(len).ok_or(Error::TooLarge)?;
    let total_field = u32::try_from(total).map_err(|_| Error::TooLarge)?;
    let mut out = Vec::new();
    out.try_reserve_exact(total).map_err(|_| Error::TooLarge)?;
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&total_field.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&(BITS_OFFSET as u32).to_le_bytes());
    out.extend_from_slice(&(V4_HEADER as u32).to_le_bytes());
    out.extend_from_slice(&width_field.to_le_bytes());
    out.extend_from_slice(&height_field.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&32_u16.to_le_bytes());
    out.extend_from_slice(&3_u32.to_le_bytes());
    out.extend_from_slice(&(len as u32).to_le_bytes());
    // 72 dpi, no palette
    out.extend_from_slice(&2835_u32.to_le_bytes());
    out.extend_from_slice(&2835_u32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    for mask in [0x00FF_0000_u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000] {
        out.extend_from_slice(&mask.to_le_bytes());
    }
    out.extend_from_slice(&SRGB.to_le_bytes());
    // endpoints and gamma
    out.resize(BITS_OFFSET, 0);
    out.resize(total, 0);
    let body = &mut out[BITS_OFFSET..];
    for (src, dst) in image
        .pixels
        .chunks_exact(row)
        .rev()
        .zip(body.chunks_exact_mut(row))
    {
        for (s, d) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<4>().0.iter_mut())
        {
            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
        }
    }
    Ok(out)
}
