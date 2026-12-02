//! PNG output: RGBA8 rows in zlib stored blocks, so nothing is compressed.

use alloc::vec::Vec;

use crate::{Error, Image};

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const STORED_BLOCK: usize = 0xFFFF;
const ADLER_MODULUS: u64 = 65_521;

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
    for line in image.pixels.chunks_exact(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut header = [0_u8; 13];
    header[0..4].copy_from_slice(&image.width.to_be_bytes());
    header[4..8].copy_from_slice(&image.height.to_be_bytes());
    header[8] = 8;
    header[9] = 6;

    let mut out = Vec::with_capacity(raw.len() + raw.len() / STORED_BLOCK * 5 + 256);
    out.extend_from_slice(&SIGNATURE);
    push_chunk(&mut out, b"IHDR", &header)?;
    push_chunk(&mut out, b"IDAT", &zlib_stored(&raw))?;
    push_chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + raw.len() / STORED_BLOCK * 5 + 11);
    out.extend_from_slice(&[0x78, 0x01]);
    let mut blocks = raw.chunks(STORED_BLOCK).peekable();
    while let Some(block) = blocks.next() {
        out.push(u8::from(blocks.peek().is_none()));
        let len = u16::try_from(block.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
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

fn adler32(bytes: &[u8]) -> u32 {
    let (mut low, mut high) = (1_u64, 0_u64);
    for chunk in bytes.chunks(5552) {
        for &byte in chunk {
            low += u64::from(byte);
            high += low;
        }
        low %= ADLER_MODULUS;
        high %= ADLER_MODULUS;
    }
    u32::try_from((high << 16) | low).unwrap_or(u32::MAX)
}
