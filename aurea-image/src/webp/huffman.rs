//! Canonical prefix codes as WebP's lossless bitstream stores them: simple codes, and codes whose
//! lengths are themselves coded with a code-length code.

use crate::webp::wrap::Low;
use alloc::vec;
use alloc::vec::Vec;

use super::bits::BitReader;
use crate::Error;

/// A canonical prefix code. Decoding walks the lengths one bit at a time, so the code takes
/// memory proportional to its alphabet, not to its longest code.
pub(crate) struct Code {
    /// How many symbols have each code length, lengths 1 to 15.
    counts: [u16; 16],
    /// The symbols ordered by code length, then by value.
    symbols: Vec<u16>,
    /// The only symbol of a one-symbol code, which takes no bits to read.
    single: Option<u16>,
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
                    single: Some(last),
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
        Ok(Self {
            counts,
            symbols,
            single: None,
        })
    }

    /// The next symbol of the code.
    pub(crate) fn read(&self, reader: &mut BitReader<'_>) -> Result<u16, Error> {
        if let Some(symbol) = self.single {
            return Ok(symbol);
        }
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for length in 1..16 {
            code |= reader.bit()? as i32;
            let count = i32::from(self.counts[length]);
            if code < first + count {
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
    fn one_symbol_code_reads_no_bits() {
        let code = Code::build(&[0, 3, 0]).unwrap();
        let mut reader = BitReader::new(&[]);
        assert_eq!(code.read(&mut reader), Ok(1));
    }

    #[test]
    fn canonical_codes_follow_length_then_value() {
        // Lengths 2, 2, 1: symbol 2 is "0", symbols 0 and 1 are "10" and "11".
        let code = Code::build(&[2, 2, 1]).unwrap();
        let mut reader = BitReader::new(&[0b0111_0010]);
        // Bits from the stream, first bit first: 0, 1, 0, 0, 1, 1, 1, 0.
        assert_eq!(code.read(&mut reader), Ok(2));
        assert_eq!(code.read(&mut reader), Ok(0));
        assert_eq!(code.read(&mut reader), Ok(2));
        assert_eq!(code.read(&mut reader), Ok(1));
    }

    #[test]
    fn oversubscribed_lengths_are_damaged() {
        assert!(Code::build(&[1, 1, 1]).is_err());
    }
}
