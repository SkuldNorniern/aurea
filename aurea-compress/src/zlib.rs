//! zlib and DEFLATE (RFC 1950, 1951). Output stops at `size`, the size the caller expects.
// casts are bit counts and symbols, all under 2^16
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use crate::Error;
use alloc::vec;
use alloc::vec::Vec;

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

/// A complete lookup over the longest code: indexed by the next `bits` input bits, each entry is
/// `symbol << 4 | length`, zero where no code matches.
struct Table {
    bits: u32,
    entries: Vec<u32>,
}

impl Table {
    fn new(lengths: &[u8]) -> Result<Self, Error> {
        let mut count = [0u32; 16];
        for &length in lengths {
            count[usize::from(length)] += 1;
        }
        count[0] = 0;
        let bits = (1..16).rev().find(|&len| count[len] > 0).unwrap_or(1) as u32;
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for len in 1..16 {
            code = (code + count[len - 1]) << 1;
            next[len] = code;
            if code + count[len] > 1 << len {
                return Err(Error::Damaged);
            }
        }
        let mut entries = vec![0u32; 1 << bits];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length == 0 {
                continue;
            }
            let len = u32::from(length);
            let code = next[usize::from(length)];
            next[usize::from(length)] += 1;
            let reversed = code.reverse_bits() >> (32 - len);
            let entry = (symbol as u32) << 4 | len;
            for index in (reversed..1 << bits).step_by(1 << len) {
                entries[index as usize] = entry;
            }
        }
        Ok(Self { bits, entries })
    }
}

/// LSB-first bits over the zlib body. `buf` holds `count` unread bits; `at` is the next byte not
/// yet loaded into it.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    buf: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 56 && self.at < self.bytes.len() {
            self.buf |= u64::from(self.bytes[self.at]) << self.count;
            self.count += 8;
            self.at += 1;
        }
    }

    fn consume(&mut self, count: u32) {
        self.buf >>= count;
        self.count -= count;
    }

    fn take(&mut self, count: u32) -> Result<u32, Error> {
        self.fill();
        if self.count < count {
            return Err(Error::Damaged);
        }
        let value = (self.buf & ((1u64 << count) - 1)) as u32;
        self.consume(count);
        Ok(value)
    }

    fn symbol(&mut self, table: &Table) -> Result<u16, Error> {
        self.fill();
        let entry = table.entries[(self.buf & ((1u64 << table.bits) - 1)) as usize];
        let length = entry & 15;
        if length == 0 || self.count < length {
            return Err(Error::Damaged);
        }
        self.consume(length);
        Ok((entry >> 4) as u16)
    }

    /// Discards the rest of the current byte and returns the whole bytes still buffered to the
    /// input, so a stored block can be read byte-wise from the position that follows.
    fn align(&mut self) -> usize {
        let at = self.at - (self.count / 8) as usize;
        self.buf = 0;
        self.count = 0;
        self.at = at;
        at
    }
}

/// Inflates a zlib stream whose output must be exactly `size` bytes into `out`.
pub fn inflate(stream: &[u8], size: usize, out: &mut Vec<u8>) -> Result<(), Error> {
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
        buf: 0,
        count: 0,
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
                let literals = Table::new(&lengths)?;
                let distances = Table::new(&[5u8; 30])?;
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
    let at = bits.align();
    let head = bits.bytes.get(at..at + 4).ok_or(Error::Damaged)?;
    let length = usize::from(u16::from_le_bytes([head[0], head[1]]));
    let complement = u16::from_le_bytes([head[2], head[3]]);
    if complement != !(length as u16) {
        return Err(Error::Damaged);
    }
    let body = bits
        .bytes
        .get(at + 4..at + 4 + length)
        .ok_or(Error::Damaged)?;
    if out.len() + length > size {
        return Err(Error::Damaged);
    }
    out.extend_from_slice(body);
    bits.at = at + 4 + length;
    Ok(())
}

fn dynamic_tables(bits: &mut Bits<'_>) -> Result<(Table, Table), Error> {
    let literal_count = bits.take(5)? as usize + 257;
    let distance_count = bits.take(5)? as usize + 1;
    let code_count = bits.take(4)? as usize + 4;
    let mut code_lengths = [0u8; 19];
    for &index in &ORDER[..code_count] {
        code_lengths[index] = bits.take(3)? as u8;
    }
    let codes = Table::new(&code_lengths)?;
    let mut lengths = vec![0u8; literal_count + distance_count];
    let mut at = 0usize;
    while at < lengths.len() {
        let symbol = bits.symbol(&codes)?;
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
                repeat(&mut lengths, &mut at, previous, times)?;
            }
            17 | 18 => {
                let times = if symbol == 17 {
                    bits.take(3)? as usize + 3
                } else {
                    bits.take(7)? as usize + 11
                };
                repeat(&mut lengths, &mut at, 0, times)?;
            }
            _ => return Err(Error::Damaged),
        }
    }
    Ok((
        Table::new(&lengths[..literal_count])?,
        Table::new(&lengths[literal_count..])?,
    ))
}

fn repeat(lengths: &mut [u8], at: &mut usize, value: u8, times: usize) -> Result<(), Error> {
    if *at + times > lengths.len() {
        return Err(Error::Damaged);
    }
    lengths[*at..*at + times].fill(value);
    *at += times;
    Ok(())
}

fn block(
    bits: &mut Bits<'_>,
    literals: &Table,
    distances: &Table,
    size: usize,
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    loop {
        let symbol = bits.symbol(literals)?;
        match symbol {
            0..=255 => {
                if out.len() == size {
                    return Err(Error::Damaged);
                }
                out.push(symbol as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let index = usize::from(symbol - 257);
                let length = usize::from(LENGTH_BASE[index])
                    + bits.take(u32::from(LENGTH_EXTRA[index]))? as usize;
                let far = usize::from(bits.symbol(distances)?);
                if far >= DISTANCE_BASE.len() {
                    return Err(Error::Damaged);
                }
                let distance = usize::from(DISTANCE_BASE[far])
                    + bits.take(u32::from(DISTANCE_EXTRA[far]))? as usize;
                if distance > out.len() || out.len() + length > size {
                    return Err(Error::Damaged);
                }
                copy_match(out, distance, length);
            }
            _ => return Err(Error::Damaged),
        }
    }
}

/// Appends `length` bytes starting `distance` back. When the match overlaps its own output, each
/// chunk is at most `distance` long, so it repeats the bytes already written.
fn copy_match(out: &mut Vec<u8>, distance: usize, length: usize) {
    let mut remaining = length;
    while remaining > 0 {
        let chunk = remaining.min(distance);
        let from = out.len() - distance;
        out.extend_from_within(from..from + chunk);
        remaining -= chunk;
    }
}
