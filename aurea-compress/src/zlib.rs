//! zlib streams (RFC 1950) of DEFLATE blocks (RFC 1951). [`inflate`] is given the output size,
//! and a stream that would write past it is `Damaged`. [`deflate`] writes them.
// casts are bit counts and symbols, all under 2^16
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

mod deflate;

pub use deflate::deflate;

use crate::Error;
use crate::adler::Adler;
use alloc::boxed::Box;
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

/// Bits the first level of a [`Table`] looks at. Longer codes go through a second level.
const FIRST: u32 = 10;
const FIRST_SIZE: usize = 1 << FIRST;

// An entry says what its code means, so decoding needs no other lookup: code length in bits 0..4,
// extra bits to read in 4..8, the kind in 8..10, the value from 16. Zero where no code matches.
const LITERAL: u32 = 0;
const MATCH: u32 = 1 << 8;
const END: u32 = 2 << 8;
/// Second level: the value is where it starts, the length field how many bits index it.
const LINK: u32 = 3 << 8;
const KIND: u32 = 3 << 8;

/// What a table's symbols mean.
#[derive(Clone, Copy)]
enum Alphabet {
    /// Literals, end of block and match lengths.
    Lengths,
    /// Match distances.
    Distances,
    /// Code lengths, read as plain symbols.
    Codes,
}

impl Alphabet {
    /// The entry for `symbol` without its code length, `None` for a symbol that can't appear.
    fn meaning(self, symbol: usize) -> Option<u32> {
        let matched = |base: u16, extra: u8| MATCH | u32::from(extra) << 4 | u32::from(base) << 16;
        match (self, symbol) {
            (Self::Lengths, 0..=255) | (Self::Codes, _) => Some(LITERAL | (symbol as u32) << 16),
            (Self::Lengths, 256) => Some(END),
            (Self::Lengths, 257..=285) => Some(matched(
                LENGTH_BASE[symbol - 257],
                LENGTH_EXTRA[symbol - 257],
            )),
            (Self::Distances, 0..=29) => {
                Some(matched(DISTANCE_BASE[symbol], DISTANCE_EXTRA[symbol]))
            }
            _ => None,
        }
    }
}

/// Two level lookup. The first level is indexed by the next [`FIRST`] input bits; it is a fixed
/// array, so that index needs no bounds check. Codes longer than [`FIRST`] bits link to a run of
/// the second level. A stream makes its tables once and rebuilds them for each block.
struct Table {
    first: Box<[u32; FIRST_SIZE]>,
    second: Vec<u32>,
}

impl Table {
    fn empty() -> Self {
        Self {
            first: Box::new([0; FIRST_SIZE]),
            second: Vec::new(),
        }
    }

    /// The table for code `lengths`, in place of what it held.
    fn build(&mut self, lengths: &[u8], alphabet: Alphabet) -> Result<(), Error> {
        let mut count = [0u32; 16];
        for &length in lengths {
            count[usize::from(length)] += 1;
        }
        count[0] = 0;
        let longest = (1..16).rev().find(|&len| count[len] > 0).unwrap_or(1) as u32;
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for len in 1..16 {
            code = (code + count[len - 1]) << 1;
            next[len] = code;
            if code + count[len] > 1 << len {
                return Err(Error::Damaged);
            }
        }
        let rest = longest.saturating_sub(FIRST);
        let table = self;
        table.first.fill(0);
        table.second.clear();
        for (symbol, &length) in lengths.iter().enumerate() {
            if length == 0 {
                continue;
            }
            let len = u32::from(length);
            let code = next[usize::from(length)];
            next[usize::from(length)] += 1;
            let reversed = code.reverse_bits() >> (32 - len);
            let Some(meaning) = alphabet.meaning(symbol) else {
                continue;
            };
            let entry = meaning | len;
            if len <= FIRST {
                for index in (reversed as usize..FIRST_SIZE).step_by(1 << len) {
                    table.first[index] = entry;
                }
                continue;
            }
            // long code: its first bits pick a second level run of `rest` bits
            let head = reversed as usize & (FIRST_SIZE - 1);
            if table.first[head] & KIND != LINK {
                let start = table.second.len() as u32;
                table.first[head] = LINK | start << 16 | rest;
                table.second.resize(table.second.len() + (1 << rest), 0);
            }
            let start = (table.first[head] >> 16) as usize;
            for index in ((reversed >> FIRST) as usize..1 << rest).step_by(1 << (len - FIRST)) {
                table.second[start + index] = entry;
            }
        }
        Ok(())
    }
}

/// LSB-first bits over the zlib body. `buf` holds `count` unread bits; `at` is the next byte not
/// yet loaded into it.
#[derive(Clone, Copy)]
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    buf: u64,
    count: u32,
}

impl Bits<'_> {
    #[inline]
    fn fill(&mut self) {
        // whole word at once while 8 bytes are left
        if let Some(word) = self.bytes.get(self.at..self.at + 8) {
            let word = u64::from_le_bytes(word.try_into().unwrap_or([0; 8]));
            self.buf |= word << self.count;
            self.at += ((63 - self.count) / 8) as usize;
            self.count |= 56;
            return;
        }
        while self.count <= 56 && self.at < self.bytes.len() {
            self.buf |= u64::from(self.bytes[self.at]) << self.count;
            self.count += 8;
            self.at += 1;
        }
    }

    #[inline]
    fn consume(&mut self, count: u32) {
        self.buf >>= count;
        self.count -= count;
    }

    fn take(&mut self, count: u32) -> Result<u32, Error> {
        self.fill();
        self.read(count)
    }

    /// Like [`Bits::take`] without the refill.
    #[inline]
    fn read(&mut self, count: u32) -> Result<u32, Error> {
        if self.count < count {
            return Err(Error::Damaged);
        }
        let value = (self.buf & ((1u64 << count) - 1)) as u32;
        self.consume(count);
        Ok(value)
    }

    /// The next symbol of a code length table, as a plain number.
    fn symbol(&mut self, table: &Table) -> Result<u16, Error> {
        self.fill();
        Ok((self.entry(table)? >> 16) as u16)
    }

    /// The next entry of `table`, its code consumed. No refill.
    #[inline]
    fn entry(&mut self, table: &Table) -> Result<u32, Error> {
        let mut entry = table.first[self.buf as usize & (FIRST_SIZE - 1)];
        if entry & KIND == LINK {
            let bits = entry & 15;
            let index = (entry >> 16) as usize + ((self.buf >> FIRST) as usize & ((1 << bits) - 1));
            entry = *table.second.get(index).ok_or(Error::Damaged)?;
        }
        let length = entry & 15;
        if length == 0 || self.count < length {
            return Err(Error::Damaged);
        }
        self.consume(length);
        Ok(entry)
    }

    /// A match entry's value: its base plus its extra bits. No refill.
    #[inline]
    fn value(&mut self, entry: u32) -> Result<usize, Error> {
        let extra = self.read((entry >> 4) & 15)?;
        Ok((entry >> 16) as usize + extra as usize)
    }

    /// Drops the bits left in the current byte and gives back the whole bytes still buffered, so
    /// a stored block reads from the returned input position.
    fn align(&mut self) -> usize {
        let at = self.at - (self.count / 8) as usize;
        self.buf = 0;
        self.count = 0;
        self.at = at;
        at
    }
}

/// Most output one input byte can give. A match costs at least 2 bits (a length code and a
/// distance code), so four matches of 258 bytes per byte.
pub const MAX_RATIO: usize = 1032;

/// Inflates the zlib stream `stream` into `out`, which is cleared first. The output must be
/// exactly `size` bytes and the Adler-32 trailer must match. On error `out` may hold partial
/// output. Memory is capped by the input, so a `size` the stream can't reach fails as `Damaged`.
///
/// ```
/// use aurea_compress::{Error, zlib};
///
/// // zlib stream with one stored block holding "hi"
/// let stream = [
///     0x78, 0x01, // zlib header
///     0x01, 0x02, 0x00, 0xfd, 0xff, b'h', b'i', // final stored block: LEN, NLEN, data
///     0x01, 0x3b, 0x00, 0xd2, // Adler-32 of "hi"
/// ];
/// let mut out = Vec::new();
/// zlib::inflate(&stream, 2, &mut out).unwrap();
/// assert_eq!(out, b"hi");
/// assert_eq!(zlib::inflate(&stream, 3, &mut out), Err(Error::Damaged));
/// ```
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
    // never reserve past what the stream can make
    let reachable = stream.len().saturating_mul(MAX_RATIO);
    out.try_reserve_exact(size.min(reachable))
        .map_err(|_| Error::TooLarge)?;
    out.resize(size.min(reachable), 0);
    let mut out = Output { buf: out, at: 0 };
    let mut bits = Bits {
        bytes: &stream[2..],
        at: 0,
        buf: 0,
        count: 0,
    };
    let mut adler = Adler::default();
    let (mut codes, mut literals, mut distances) = (Table::empty(), Table::empty(), Table::empty());
    loop {
        let last = bits.take(1)?;
        let block_start = out.at;
        match bits.take(2)? {
            0 => stored(&mut bits, &mut out)?,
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
                literals.build(&lengths, Alphabet::Lengths)?;
                distances.build(&[5u8; 30], Alphabet::Distances)?;
                block(&mut bits, &literals, &distances, &mut out)?;
            }
            2 => {
                dynamic_tables(&mut bits, &mut codes, &mut literals, &mut distances)?;
                block(&mut bits, &literals, &distances, &mut out)?;
            }
            _ => return Err(Error::Damaged),
        }
        // while the block's output is still in cache
        adler.update(&out.buf[block_start..out.at]);
        if last == 1 {
            break;
        }
    }
    if out.at != size {
        return Err(Error::Damaged);
    }
    let at = bits.align();
    let trailer = bits.bytes.get(at..at + 4).ok_or(Error::Damaged)?;
    if u32::from_be_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]) != adler.value() {
        return Err(Error::Damaged);
    }
    Ok(())
}

/// The output, sized up front, and how much of it is written.
struct Output<'a> {
    buf: &'a mut [u8],
    at: usize,
}

impl Output<'_> {
    #[inline]
    fn push(&mut self, byte: u8) -> Result<(), Error> {
        let slot = self.buf.get_mut(self.at).ok_or(Error::Damaged)?;
        *slot = byte;
        self.at += 1;
        Ok(())
    }

    fn extend(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self.at + bytes.len();
        self.buf
            .get_mut(self.at..end)
            .ok_or(Error::Damaged)?
            .copy_from_slice(bytes);
        self.at = end;
        Ok(())
    }

    /// Writes `length` bytes from `distance` back. An overlapping match repeats what is already
    /// written.
    #[inline]
    fn copy(&mut self, distance: usize, length: usize) -> Result<(), Error> {
        let at = self.at;
        if distance == 0 || distance > at || length > self.buf.len() - at {
            return Err(Error::Damaged);
        }
        if distance >= length && length > 32 {
            // no overlap and long: one move, at memmove's full width
            self.buf
                .copy_within(at - distance..at - distance + length, at);
        } else if distance >= 16 && at + length + 16 <= self.buf.len() {
            // whole 16 byte chunks, the last may run past: what follows overwrites it
            let mut done = 0;
            while done < length {
                let from = at - distance + done;
                self.buf.copy_within(from..from + 16, at + done);
                done += 16;
            }
        } else {
            // copied bytes repeat every `distance`, each copy can take twice as much
            let mut done = 0;
            let mut span = distance;
            while done < length {
                let chunk = (length - done).min(span);
                let from = at + done - span;
                self.buf.copy_within(from..from + chunk, at + done);
                done += chunk;
                span += chunk;
            }
        }
        self.at = at + length;
        Ok(())
    }
}

fn stored(bits: &mut Bits<'_>, out: &mut Output) -> Result<(), Error> {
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
    out.extend(body)?;
    bits.at = at + 4 + length;
    Ok(())
}

/// Reads a dynamic block's code lengths and builds its tables, `codes` for the lengths' own code.
fn dynamic_tables(
    bits: &mut Bits<'_>,
    codes: &mut Table,
    literals: &mut Table,
    distances: &mut Table,
) -> Result<(), Error> {
    let literal_count = bits.take(5)? as usize + 257;
    let distance_count = bits.take(5)? as usize + 1;
    let code_count = bits.take(4)? as usize + 4;
    let mut code_lengths = [0u8; 19];
    for &index in &ORDER[..code_count] {
        code_lengths[index] = bits.take(3)? as u8;
    }
    codes.build(&code_lengths, Alphabet::Codes)?;
    let mut all = [0u8; 286 + 32];
    let lengths = all
        .get_mut(..literal_count + distance_count)
        .ok_or(Error::Damaged)?;
    let mut at = 0usize;
    while at < lengths.len() {
        let symbol = bits.symbol(codes)?;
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
                repeat(lengths, &mut at, previous, times)?;
            }
            17 | 18 => {
                let times = if symbol == 17 {
                    bits.take(3)? as usize + 3
                } else {
                    bits.take(7)? as usize + 11
                };
                repeat(lengths, &mut at, 0, times)?;
            }
            _ => return Err(Error::Damaged),
        }
    }
    literals.build(&lengths[..literal_count], Alphabet::Lengths)?;
    distances.build(&lengths[literal_count..], Alphabet::Distances)
}

fn repeat(lengths: &mut [u8], at: &mut usize, value: u8, times: usize) -> Result<(), Error> {
    if *at + times > lengths.len() {
        return Err(Error::Damaged);
    }
    lengths[*at..*at + times].fill(value);
    *at += times;
    Ok(())
}

/// Output room for the longest match and its 16 byte copy overrun. Above this a literal skips
/// the bounds check.
const SLACK: usize = 258 + 16;

/// One Huffman block. The loop runs on copies of the bit reader and output position, so they stay
/// in registers instead of going back to memory after every code; they are written back once.
fn block(
    bits: &mut Bits<'_>,
    literals: &Table,
    distances: &Table,
    out: &mut Output,
) -> Result<(), Error> {
    let mut reader = *bits;
    let mut local = Output {
        buf: &mut *out.buf,
        at: out.at,
    };
    let done = codes(&mut reader, literals, distances, &mut local);
    out.at = local.at;
    *bits = reader;
    done
}

#[inline(always)]
fn codes(
    bits: &mut Bits<'_>,
    literals: &Table,
    distances: &Table,
    out: &mut Output,
) -> Result<(), Error> {
    loop {
        // 48 bits cover a whole match: codes of 15 bits, extras of 5 and 13
        if bits.count < 48 {
            bits.fill();
        }
        let entry = bits.entry(literals)?;
        match entry & KIND {
            // room for any match ahead: write without the checks
            LITERAL if out.buf.len() - out.at > SLACK => {
                out.buf[out.at] = (entry >> 16) as u8;
                out.at += 1;
            }
            LITERAL => out.push((entry >> 16) as u8)?,
            END => return Ok(()),
            _ => {
                let length = bits.value(entry)?;
                let distance = bits.entry(distances)?;
                let distance = bits.value(distance)?;
                out.copy(distance, length)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::inflate;
    use crate::Error;
    use alloc::vec::Vec;

    /// `b"hello hello hello hello, aurea!"` three times, from zlib at level 9.
    const HELLO: [u8; 28] = [
        0x78, 0xda, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0x75, 0x14, 0x12, 0x4b,
        0x8b, 0x52, 0x13, 0x15, 0x33, 0x28, 0x92, 0x06, 0x00, 0x37, 0x95, 0x21, 0x82,
    ];

    #[test]
    fn inflates_and_checks_the_checksum() {
        let mut out = Vec::new();
        inflate(&HELLO, 93, &mut out).expect("inflates");
        assert_eq!(out, b"hello hello hello hello, aurea!".repeat(3));
        let mut bad = HELLO;
        bad[27] ^= 1;
        assert_eq!(inflate(&bad, 93, &mut out), Err(Error::Damaged));
        assert_eq!(inflate(&HELLO, 92, &mut out), Err(Error::Damaged));
        assert_eq!(inflate(&HELLO[..20], 93, &mut out), Err(Error::Damaged));
    }

    #[test]
    fn a_size_the_stream_cant_reach_allocates_nothing_big() {
        let mut out = Vec::new();
        assert_eq!(
            inflate(&HELLO, usize::MAX / 2, &mut out),
            Err(Error::Damaged)
        );
        assert!(out.capacity() <= HELLO.len() * super::MAX_RATIO);
    }
}
