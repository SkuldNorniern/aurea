//! PNG output: RGBA8 rows, each behind the filter that suits it, deflated.

use alloc::vec;
use alloc::vec::Vec;
use aurea_compress::zlib::deflate;

use super::filter::filter_rgba;

use crate::{Error, Image};

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

const CRC_TABLE: [u32; 256] = crc_table();

const fn crc_table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

/// Encodes `image` as a PNG file. See [`encode_png`](crate::encode_png).
pub fn encode(image: &Image) -> Result<Vec<u8>, Error> {
    if image.width == 0 || image.height == 0 {
        return Err(Error::Damaged);
    }
    let row = usize::try_from(image.width).map_err(|_| Error::TooLarge)? * 4;
    let rows = usize::try_from(image.height).map_err(|_| Error::TooLarge)?;
    if row.checked_mul(rows) != Some(image.pixels.len()) {
        return Err(Error::Damaged);
    }
    let mut raw = Vec::with_capacity((row + 1) * rows);
    let mut trial = vec![0; row * 5];
    let mut above: &[u8] = &vec![0; row];
    for line in image.pixels.chunks_exact(row) {
        filter_rgba(line, above, &mut trial, &mut raw);
        above = line;
    }
    let mut packed = Vec::with_capacity(raw.len() / 4 + 64);
    deflate(&raw, &mut packed);
    let mut header = [0_u8; 13];
    header[0..4].copy_from_slice(&image.width.to_be_bytes());
    header[4..8].copy_from_slice(&image.height.to_be_bytes());
    header[8] = 8;
    header[9] = 6;

    let mut out = Vec::with_capacity(packed.len() + 64);
    out.extend_from_slice(&SIGNATURE);
    push_chunk(&mut out, b"IHDR", &header)?;
    push_chunk(&mut out, b"IDAT", &packed)?;
    push_chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> Result<(), Error> {
    let length = u32::try_from(data.len()).map_err(|_| Error::TooLarge)?;
    out.extend_from_slice(&length.to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc = CRC_TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}
