//! Canonical prefix codes as WebP's lossless bitstream stores them: simple codes, and codes whose
//! lengths are themselves coded with a code-length code.

use crate::webp::wrap::Low;
use alloc::vec;
use alloc::vec::Vec;

use super::bits::BitReader;
use crate::{Error, filled};

/// Most bits looked up at once. A picture can have thousands of codes, so tables stay small.
const TABLE_BITS: usize = 8;

/// A canonical prefix code. Codes of up to [`TABLE_BITS`] are looked up, longer ones are walked one
/// bit at a time.
pub(crate) struct Code {
    /// How many symbols have each code length, lengths 1 to 15.
    counts: [u16; 16],
    /// The symbols ordered by code length, then by value.
    symbols: Vec<u16>,
    /// The length and symbol of the code each run of bits starts with, 0 for a longer one. As many
    /// as a power of two, one for a code of one symbol, which takes no bits to read.
    table: Vec<(u8, u16)>,
}

impl Code {
    /// Builds the canonical code for `lengths`, where zero means the symbol is unused.
    fn build(lengths: &[u8]) -> Result<Self, Error> {
        let mut counts = [0u16; 16];
        let mut used = 0usize;
        let mut last = 0u16;
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                counts[usize::from(length)] += 1;
                used += 1;
                last = symbol.low_u16();
            }
        }
        match used {
            0 => return Err(Error::Damaged),
            1 => {
                return Ok(Self {
                    counts,
                    symbols: vec![last],
                    table: vec![(0, last)],
                });
            }
            _ => {}
        }
        // More codes of some length than the tree has room for is not a code.
        let mut room: i32 = 1;
        for &count in &counts[1..] {
            room = (room << 1) - i32::from(count);
            if room < 0 {
                return Err(Error::Damaged);
            }
        }
        let mut next = [0u16; 16];
        for length in 1..15 {
            next[length + 1] = next[length] + counts[length];
        }
        let mut symbols = vec![0u16; used];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                let slot = &mut next[usize::from(length)];
                symbols[usize::from(*slot)] = symbol.low_u16();
                *slot += 1;
            }
        }
        let table = table(&counts, &symbols)?;
        Ok(Self {
            counts,
            symbols,
            table,
        })
    }

    /// The next symbol of the code.
    #[inline(always)]
    pub(crate) fn read(&self, reader: &mut BitReader<'_>) -> Result<u16, Error> {
        let bits = reader.peek();
        let place = bits.low_u32() as usize & (self.table.len() - 1);
        let (length, symbol) = self.table[place];
        if length > 0 || self.table.len() == 1 {
            reader.skip(length.into())?;
            return Ok(symbol);
        }
        self.walk(reader, bits)
    }

    #[cold]
    fn walk(&self, reader: &mut BitReader<'_>, mut bits: u64) -> Result<u16, Error> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for length in 1..16 {
            code |= (bits & 1) as i32;
            bits >>= 1;
            let count = i32::from(self.counts[length]);
            if code < first + count {
                reader.skip(length.low_u32())?;
                // `code` is at least `first` here, so the index is not negative
                return Ok(self.symbols[(index + code - first).unsigned_abs() as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::Damaged)
    }
}

/// The lookup table of a code with two symbols or more.
fn table(counts: &[u16; 16], symbols: &[u16]) -> Result<Vec<(u8, u16)>, Error> {
    let longest = counts.iter().rposition(|&count| count > 0).unwrap_or(1);
    let bits = longest.min(TABLE_BITS);
    let mut table = filled(1 << bits, (0, 0))?;
    let mut symbols = symbols.iter();
    let mut code = 0_usize;
    for (length, &count) in counts.iter().enumerate().take(bits + 1).skip(1) {
        code <<= 1;
        for &symbol in symbols.by_ref().take(count.into()) {
            // the first bit of a code is its highest, but the lowest of those read
            let start = code.reverse_bits() >> (usize::BITS - length.low_u32());
            for slot in table.iter_mut().skip(start).step_by(1 << length) {
                *slot = (length.low_u8(), symbol);
            }
            code += 1;
        }
    }
    Ok(table)
}

/// The order in which a normal code stores the lengths of its code-length code.
const CODE_LENGTH_ORDER: [usize; 19] = [
    17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

/// Reads one prefix code over an alphabet of `alphabet` symbols.
pub(crate) fn read_code(reader: &mut BitReader<'_>, alphabet: usize) -> Result<Code, Error> {
    if reader.bit()? == 1 {
        // Simple code: one or two symbols, the first of 1 or 8 bits, the second of 8 bits.
        let count = reader.bit()? + 1;
        let first_wide = reader.bit()? == 1;
        let first = reader.bits(if first_wide { 8 } else { 1 })? as usize;
        if first >= alphabet {
            return Err(Error::Damaged);
        }
        if count == 1 {
            let mut lengths = vec![0u8; alphabet];
            lengths[first] = 1;
            return Code::build(&lengths);
        }
        let second = reader.bits(8)? as usize;
        if second >= alphabet || second == first {
            return Err(Error::Damaged);
        }
        let mut lengths = vec![0u8; alphabet];
        lengths[first] = 1;
        lengths[second] = 1;
        return Code::build(&lengths);
    }

    let code_length_count = reader.bits(4)? as usize + 4;
    let mut code_length_lengths = [0u8; 19];
    for &slot in &CODE_LENGTH_ORDER[..code_length_count] {
        code_length_lengths[slot] = reader.bits(3)?.low_u8();
    }
    let code_length_code = Code::build(&code_length_lengths)?;

    // The code-length symbols read so far are limited to `max_symbol`, which may be less than the
    // alphabet when the stream says so.
    let mut max_symbol = if reader.bit()? == 1 {
        let length_bits = 2 + 2 * reader.bits(3)?;
        2 + reader.bits(length_bits)? as usize
    } else {
        alphabet
    };
    if max_symbol > alphabet {
        return Err(Error::Damaged);
    }
    let mut lengths = vec![0u8; alphabet];
    let mut symbol = 0usize;
    let mut previous = 8u8;
    while symbol < alphabet {
        if max_symbol == 0 {
            break;
        }
        max_symbol -= 1;
        let code_length = code_length_code.read(reader)?;
        if code_length < 16 {
            lengths[symbol] = code_length.low_u8();
            symbol += 1;
            if code_length != 0 {
                previous = code_length.low_u8();
            }
            continue;
        }
        let (repeat, value) = match code_length {
            16 => (3 + reader.bits(2)? as usize, previous),
            17 => (3 + reader.bits(3)? as usize, 0),
            _ => (11 + reader.bits(7)? as usize, 0),
        };
        if symbol + repeat > alphabet {
            return Err(Error::Damaged);
        }
        lengths[symbol..symbol + repeat].fill(value);
        symbol += repeat;
    }
    Code::build(&lengths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversubscribed_lengths_are_damaged() {
        assert!(Code::build(&[1, 1, 1]).is_err());
    }
}
