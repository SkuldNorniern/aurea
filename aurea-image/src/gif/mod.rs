//! GIF: the first frame on a transparent canvas of the logical screen size, with local or global
//! colour tables, transparency and interlacing.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::{Error, Limits};
use alloc::vec::Vec;

mod lzw;

fn le16(bytes: &[u8], at: usize) -> Result<usize, Error> {
    let low = *bytes.get(at).ok_or(Error::Damaged)?;
    let high = *bytes.get(at + 1).ok_or(Error::Damaged)?;
    Ok(usize::from(u16::from_le_bytes([low, high])))
}

#[allow(clippy::cognitive_complexity)]
pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    rgba: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let width = le16(bytes, 6)?;
    let height = le16(bytes, 8)?;
    let count = limits.rgba_len(width as u32, height as u32)?;
    let flags = *bytes.get(10).ok_or(Error::Damaged)?;
    let mut at = 13;
    let mut global: &[u8] = &[];
    if flags & 0x80 != 0 {
        let size = 3 << ((flags & 7) + 1);
        global = bytes.get(at..at + size).ok_or(Error::Damaged)?;
        at += size;
    }
    let mut transparent: Option<u8> = None;
    loop {
        match *bytes.get(at).ok_or(Error::Damaged)? {
            0x21 => {
                let label = *bytes.get(at + 1).ok_or(Error::Damaged)?;
                at += 2;
                if label == 0xF9 && bytes.get(at).copied() == Some(4) {
                    let packed = *bytes.get(at + 1).ok_or(Error::Damaged)?;
                    if packed & 1 != 0 {
                        transparent = Some(*bytes.get(at + 4).ok_or(Error::Damaged)?);
                    }
                }
                at = skip_blocks(bytes, at)?;
            }
            0x2C => break,
            _ => return Err(Error::Damaged),
        }
    }
    let left = le16(bytes, at + 1)?;
    let top = le16(bytes, at + 3)?;
    let frame_w = le16(bytes, at + 5)?;
    let frame_h = le16(bytes, at + 7)?;
    let packed = *bytes.get(at + 9).ok_or(Error::Damaged)?;
    at += 10;
    let mut palette = global;
    if packed & 0x80 != 0 {
        let size = 3 << ((packed & 7) + 1);
        palette = bytes.get(at..at + size).ok_or(Error::Damaged)?;
        at += size;
    }
    let interlaced = packed & 0x40 != 0;
    let min_code = u32::from(*bytes.get(at).ok_or(Error::Damaged)?);
    if !(1..=11).contains(&min_code) {
        return Err(Error::Damaged);
    }
    at += 1;
    let mut data = Vec::new();
    loop {
        let size = usize::from(*bytes.get(at).ok_or(Error::Damaged)?);
        at += 1;
        if size == 0 {
            break;
        }
        data.extend_from_slice(bytes.get(at..at + size).ok_or(Error::Damaged)?);
        at += size;
    }
    let pixels = frame_w.checked_mul(frame_h).ok_or(Error::Damaged)?;
    if pixels as u64 > limits.max_pixels {
        return Err(Error::TooLarge);
    }
    let indices = lzw::decode(&data, min_code, pixels)?;

    rgba.clear();
    rgba.try_reserve_exact(count).map_err(|_| Error::TooLarge)?;
    rgba.resize(count, 0);
    let rows: Vec<usize> = if interlaced {
        [(0, 8), (4, 8), (2, 4), (1, 2)]
            .iter()
            .flat_map(|&(start, step)| (start..frame_h).step_by(step))
            .collect()
    } else {
        (0..frame_h).collect()
    };
    for (source_row, &row) in rows.iter().enumerate() {
        let y = top + row;
        if y >= height {
            continue;
        }
        for column in 0..frame_w {
            let x = left + column;
            if x >= width {
                continue;
            }
            let Some(&index) = indices.get(source_row * frame_w + column) else {
                continue;
            };
            if Some(index) == transparent {
                continue;
            }
            let p = usize::from(index) * 3;
            if let Some(colour) = palette.get(p..p + 3) {
                let out = (y * width + x) * 4;
                rgba[out..out + 3].copy_from_slice(colour);
                rgba[out + 3] = 255;
            }
        }
    }
    Ok((width as u32, height as u32))
}

fn skip_blocks(bytes: &[u8], mut at: usize) -> Result<usize, Error> {
    loop {
        let size = usize::from(*bytes.get(at).ok_or(Error::Damaged)?);
        at += 1 + size;
        if size == 0 {
            return Ok(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transparent_index_leaves_its_pixel_clear() {
        let mut gif = b"GIF89a\x02\x00\x01\x00\x80\x00\x00".to_vec();
        gif.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
        gif.extend_from_slice(&[0x21, 0xF9, 4, 1, 0, 0, 0, 0]);
        gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 1, 0, 0, 2]);
        let packed: u32 = 4 | (1 << 3) | (5 << 9);
        gif.extend_from_slice(&[2, packed as u8, (packed >> 8) as u8, 0, 0x3B]);
        let mut rgba = Vec::new();
        assert_eq!(decode(&gif, &Limits::default(), &mut rgba).unwrap(), (2, 1));
        assert_eq!(rgba, [255, 255, 255, 255, 0, 0, 0, 0]);
    }
}
