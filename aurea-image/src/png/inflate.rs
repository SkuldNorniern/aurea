//! zlib and DEFLATE (RFC 1950 and 1951). The output may not exceed `limit` bytes, so the size the
//! header implies is also the most a stream can make the decoder hold.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::Error;
use alloc::vec::Vec;

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    bit: u32,
}

impl Bits<'_> {
    fn next(&mut self) -> Result<u32, Error> {
        let byte = *self.bytes.get(self.at).ok_or(Error::Damaged)?;
        let value = (u32::from(byte) >> self.bit) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.at += 1;
        }
        Ok(value)
    }

    fn take(&mut self, count: u32) -> Result<u32, Error> {
        let mut value = 0u32;
        for step in 0..count {
            value |= self.next()? << step;
        }
        Ok(value)
    }

    fn align(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.at += 1;
        }
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn of(lengths: &[u8]) -> Self {
        let mut counts = [0u16; 16];
        for length in lengths {
            counts[*length as usize] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for length in 1..16 {
            offsets[length] = offsets[length - 1] + counts[length - 1];
        }
        let mut symbols = alloc::vec![0u16; lengths.len()];
        for (symbol, length) in lengths.iter().enumerate() {
            if *length != 0 {
                symbols[offsets[*length as usize] as usize] = symbol as u16;
                offsets[*length as usize] += 1;
            }
        }
        Self { counts, symbols }
    }

    fn read(&self, bits: &mut Bits<'_>) -> Result<u16, Error> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for length in 1..16 {
            code |= bits.next()? as i32;
            let count = i32::from(self.counts[length]);
            if code - first < count {
                return self
                    .symbols
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or(Error::Damaged);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::Damaged)
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Inflates a zlib stream whose output must be exactly `size` bytes into `out`.
pub(super) fn inflate(stream: &[u8], size: usize, out: &mut Vec<u8>) -> Result<(), Error> {
    if stream.len() < 2 {
        return Err(Error::Damaged);
    }
    let (method, flags) = (stream[0], stream[1]);
    if method & 0x0f != 8 || ((u16::from(method) << 8) | u16::from(flags)) % 31 != 0 {
        return Err(Error::Damaged);
    }
    if flags & 0x20 != 0 {
        return Err(Error::Unsupported);
    }
    out.clear();
    out.try_reserve_exact(size).map_err(|_| Error::TooLarge)?;
    let mut bits = Bits {
        bytes: &stream[2..],
        at: 0,
        bit: 0,
    };
    loop {
        let last = bits.take(1)?;
        match bits.take(2)? {
            0 => stored(&mut bits, size, out)?,
            1 => {
                let mut lengths = [0u8; 288];
                for (symbol, length) in lengths.iter_mut().enumerate() {
                    *length = match symbol {
                        0..=143 => 8,
                        144..=255 => 9,
                        256..=279 => 7,
                        _ => 8,
                    };
                }
                let literals = Huffman::of(&lengths);
                let distances = Huffman::of(&[5u8; 30]);
                block(&mut bits, &literals, &distances, size, out)?;
            }
            2 => {
                let (literals, distances) = dynamic_tables(&mut bits)?;
                block(&mut bits, &literals, &distances, size, out)?;
            }
            _ => return Err(Error::Damaged),
        }
        if last == 1 {
            break;
        }
    }
    if out.len() != size {
        return Err(Error::Damaged);
    }
    Ok(())
}

fn stored(bits: &mut Bits<'_>, size: usize, out: &mut Vec<u8>) -> Result<(), Error> {
    bits.align();
    let head = bits.bytes.get(bits.at..bits.at + 4).ok_or(Error::Damaged)?;
    let length = usize::from(u16::from_le_bytes([head[0], head[1]]));
    let complement = u16::from_le_bytes([head[2], head[3]]);
    if complement != !(length as u16) {
        return Err(Error::Damaged);
    }
    bits.at += 4;
    let body = bits
        .bytes
        .get(bits.at..bits.at + length)
        .ok_or(Error::Damaged)?;
    if out.len() + length > size {
        return Err(Error::Damaged);
    }
    out.extend_from_slice(body);
    bits.at += length;
    Ok(())
}

fn dynamic_tables(bits: &mut Bits<'_>) -> Result<(Huffman, Huffman), Error> {
    let literal_count = bits.take(5)? as usize + 257;
    let distance_count = bits.take(5)? as usize + 1;
    let code_count = bits.take(4)? as usize + 4;
    let mut code_lengths = [0u8; 19];
    for index in 0..code_count {
        code_lengths[ORDER[index]] = bits.take(3)? as u8;
    }
    let codes = Huffman::of(&code_lengths);
    let mut lengths = alloc::vec![0u8; literal_count + distance_count];
    let mut at = 0usize;
    while at < lengths.len() {
        let symbol = codes.read(bits)?;
        match symbol {
            0..=15 => {
                lengths[at] = symbol as u8;
                at += 1;
            }
            16 => {
                if at == 0 {
                    return Err(Error::Damaged);
                }
                let previous = lengths[at - 1];
                let times = bits.take(2)? as usize + 3;
                for _ in 0..times {
                    if at == lengths.len() {
                        return Err(Error::Damaged);
                    }
                    lengths[at] = previous;
                    at += 1;
                }
            }
            17 | 18 => {
                let times = if symbol == 17 {
                    bits.take(3)? as usize + 3
                } else {
                    bits.take(7)? as usize + 11
                };
                if at + times > lengths.len() {
                    return Err(Error::Damaged);
                }
                at += times;
            }
            _ => return Err(Error::Damaged),
        }
    }
    Ok((
        Huffman::of(&lengths[..literal_count]),
        Huffman::of(&lengths[literal_count..]),
    ))
}

fn block(
    bits: &mut Bits<'_>,
    literals: &Huffman,
    distances: &Huffman,
    size: usize,
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    loop {
        let symbol = literals.read(bits)?;
        match symbol {
            0..=255 => {
                if out.len() == size {
                    return Err(Error::Damaged);
                }
                out.push(symbol as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let index = symbol as usize - 257;
                let length = usize::from(LENGTH_BASE[index])
                    + bits.take(u32::from(LENGTH_EXTRA[index]))? as usize;
                let far = distances.read(bits)? as usize;
                if far >= DISTANCE_BASE.len() {
                    return Err(Error::Damaged);
                }
                let distance = usize::from(DISTANCE_BASE[far])
                    + bits.take(u32::from(DISTANCE_EXTRA[far]))? as usize;
                if distance > out.len() || out.len() + length > size {
                    return Err(Error::Damaged);
                }
                let from = out.len() - distance;
                for step in 0..length {
                    let byte = out[from + step];
                    out.push(byte);
                }
            }
            _ => return Err(Error::Damaged),
        }
    }
}
