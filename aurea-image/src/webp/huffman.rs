//! Canonical prefix codes as WebP's lossless bitstream stores them: simple codes, and codes whose
//! lengths are themselves coded with a code-length code.

use crate::webp::wrap::Low;
use alloc::vec;
use alloc::vec::Vec;

use super::bits::BitReader;
use crate::{Error, filled};

/// Most bits looked up at once. A picture can have thousands of codes, so tables stay small.
const TABLE_BITS: usize = 8;

/// The length in the table for bits that start no code, more than all codes of a pixel have.
const NO_CODE: u8 = 64;

/// Where the bits after a run of [`TABLE_BITS`] go on, or a symbol.
#[derive(Clone, Copy)]
struct Entry {
    /// The bits of the code. More than [`TABLE_BITS`] in the first table: of the longest code that
    /// starts so, and `value` is where the table for the bits after is.
    length: u8,
    value: u16,
}

/// A canonical prefix code, as a table for the first bits, and more behind it for longer codes.
pub(crate) struct Code {
    /// The first table is as long as a power of two, one for a code of one symbol, which takes no
    /// bits to read.
    table: Vec<Entry>,
    mask: usize,
}

/// Bits that were peeked, and how many of them were used.
pub(crate) struct Peeked {
    pub(crate) bits: u64,
    pub(crate) used: u32,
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
                let only = Entry {
                    length: 0,
                    value: last,
                };
                return Ok(Self {
                    table: vec![only],
                    mask: 0,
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
        table(&counts, &symbols)
    }

    /// The symbol, when the code has just one.
    pub(crate) fn only(&self) -> Option<u16> {
        (self.mask == 0).then(|| self.table[0].value)
    }

    /// The symbol that `peeked` starts with. After bits that are no code, more are used than there
    /// were.
    #[inline(always)]
    pub(crate) fn next(&self, peeked: &mut Peeked) -> u16 {
        let bits = peeked.bits.low_u32() as usize;
        let mut entry = self.table[bits & self.mask];
        if usize::from(entry.length) > TABLE_BITS && entry.length < NO_CODE {
            let within = (1 << (usize::from(entry.length) - TABLE_BITS)) - 1;
            entry = self.table[usize::from(entry.value) + ((bits >> TABLE_BITS) & within)];
        }
        peeked.bits = peeked.bits.unbounded_shr(entry.length.into());
        peeked.used += u32::from(entry.length);
        entry.value
    }

    /// The next symbol of the code.
    #[inline(always)]
    pub(crate) fn read(&self, reader: &mut BitReader<'_>) -> Result<u16, Error> {
        let mut peeked = reader.peeked();
        let symbol = self.next(&mut peeked);
        reader.take(&peeked)?;
        Ok(symbol)
    }
}

/// The tables of a code with two symbols or more.
fn table(counts: &[u16; 16], symbols: &[u16]) -> Result<Code, Error> {
    let none = Entry {
        length: NO_CODE,
        value: 0,
    };
    let longest = counts.iter().rposition(|&count| count > 0).unwrap_or(1);
    let bits = longest.min(TABLE_BITS);
    let mut table = filled(1 << bits, none)?;
    let mask = table.len() - 1;
    let mut symbols = symbols.iter();
    let mut code = 0_usize;
    // the first bits of the codes in the last table behind the first, and the length it is for
    let mut behind = (usize::MAX, 0);
    let mut left = *counts;
    for (length, &count) in counts.iter().enumerate().skip(1) {
        code <<= 1;
        for &symbol in symbols.by_ref().take(count.into()) {
            // the first bit of a code is its highest, but the lowest of those read
            let start = code.reverse_bits() >> (usize::BITS - length.low_u32());
            let entry = Entry {
                length: length.low_u8(),
                value: symbol,
            };
            if length <= bits {
                let slots = table.iter_mut().skip(start).step_by(1 << length);
                slots.for_each(|slot| *slot = entry);
            } else {
                let first = start & mask;
                if behind.0 != first {
                    let most = longest_behind(&left, length);
                    behind = (first, table.len());
                    table[first] = Entry {
                        length: most.low_u8(),
                        value: table.len().low_u16(),
                    };
                    let len = table.len() + (1 << (most - TABLE_BITS));
                    table
                        .try_reserve(len - table.len())
                        .map_err(|_| Error::TooLarge)?;
                    table.resize(len, none);
                }
                let slots = table[behind.1..].iter_mut();
                let slots = slots.skip(start >> TABLE_BITS);
                slots
                    .step_by(1 << (length - TABLE_BITS))
                    .for_each(|slot| *slot = entry);
            }
            left[length] -= 1;
            code += 1;
        }
    }
    Ok(Code { table, mask })
}

/// The longest code among those that start with the same [`TABLE_BITS`] bits as the next one, of
/// `length`. `left` counts the codes from that one on.
fn longest_behind(left: &[u16; 16], length: usize) -> usize {
    let mut room = 1_usize << (length - TABLE_BITS);
    let mut longest = length;
    for (length, &count) in left.iter().enumerate().skip(length) {
        if count > 0 {
            longest = length;
        }
        if room <= usize::from(count) {
            break;
        }
        room = (room - usize::from(count)) << 1;
    }
    longest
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

    #[test]
    fn codes_of_all_lengths_are_read() -> Result<(), Error> {
        // one of each length, then two of the longest; and all of them long
        let steps: Vec<u8> = (1..=15).chain([15]).collect();
        let long: Vec<u8> = [9; 256]
            .into_iter()
            .chain([11; 512])
            .chain([10; 256])
            .collect();
        for lengths in [steps, long] {
            let code = Code::build(&lengths)?;
            let mut value = 0_u32;
            for length in 1..=15_u8 {
                value <<= 1;
                for (symbol, _) in lengths.iter().enumerate().filter(|(_, it)| **it == length) {
                    let bits = value.reverse_bits() >> (32 - u32::from(length));
                    let mut peeked = Peeked {
                        bits: u64::from(bits) | u64::MAX << length,
                        used: 0,
                    };
                    assert_eq!(usize::from(code.next(&mut peeked)), symbol);
                    assert_eq!(peeked.used, length.into());
                    value += 1;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn bits_that_are_no_code_are_damaged() -> Result<(), Error> {
        let code = Code::build(&[2, 2])?;
        assert_eq!(code.read(&mut BitReader::new(&[0b0010; 8]))?, 1);
        assert!(code.read(&mut BitReader::new(&[0b0001; 8])).is_err());
        Ok(())
    }
}
