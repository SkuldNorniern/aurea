//! Huffman tables and the bit reader over entropy-coded scan data. The reader unstuffs `FF 00`
//! and feeds zeros once it reaches a marker, so a truncated scan decodes to flat samples rather
//! than reading past the end.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::Error;
use alloc::vec;
use alloc::vec::Vec;

const FAST_BITS: u32 = 9;

pub(super) struct Huffman {
    /// Lookup of the first `FAST_BITS` bits: (code length, symbol), length 0 if the code is longer.
    fast: Vec<(u8, u8)>,
    /// Per length 1..=16: the largest code of that length, or -1.
    max_code: [i32; 17],
    /// Per length: index of the first symbol of that length minus its first code.
    offset: [i32; 17],
    symbols: Vec<u8>,
}

impl Huffman {
    /// A table that decodes nothing. A scan that names a table its frame never defined reads
    /// through this and is refused.
    pub(super) fn undefined() -> Self {
        Self {
            fast: vec![(0, 0); 1 << FAST_BITS],
            max_code: [-1; 17],
            offset: [0; 17],
            symbols: Vec::new(),
        }
    }

    pub(super) fn new(counts: &[u8; 16], symbols: Vec<u8>) -> Result<Self, Error> {
        let mut table = Self {
            fast: vec![(0, 0); 1 << FAST_BITS],
            max_code: [-1; 17],
            offset: [0; 17],
            symbols,
        };
        let mut code = 0i32;
        let mut k = 0usize;
        for length in 1..=16usize {
            let n = counts[length - 1] as usize;
            table.offset[length] = k as i32 - code;
            for _ in 0..n {
                if k >= table.symbols.len() {
                    return Err(Error::Damaged);
                }
                if length as u32 <= FAST_BITS {
                    let shift = FAST_BITS - length as u32;
                    let start = (code as usize) << shift;
                    for slot in start..start + (1 << shift) {
                        if let Some(entry) = table.fast.get_mut(slot) {
                            *entry = (length as u8, table.symbols[k]);
                        }
                    }
                }
                code += 1;
                k += 1;
            }
            table.max_code[length] = if n > 0 { code - 1 } else { -1 };
            if code > 1 << length {
                return Err(Error::Damaged);
            }
            code <<= 1;
        }
        Ok(table)
    }
}

pub(super) struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buffer: u32,
    count: u32,
    /// A marker was reached; zeros are fed from here on.
    marker: bool,
}

impl<'a> Bits<'a> {
    pub(super) fn new(data: &'a [u8], at: usize) -> Self {
        Bits {
            data,
            at,
            buffer: 0,
            count: 0,
            marker: false,
        }
    }

    fn fill(&mut self) {
        while self.count <= 24 {
            let mut byte = 0u32;
            if !self.marker && self.at < self.data.len() {
                byte = u32::from(self.data[self.at]);
                if byte == 0xFF {
                    let next = self.data.get(self.at + 1).copied().unwrap_or(0);
                    if next == 0 {
                        self.at += 2;
                    } else {
                        self.marker = true;
                        byte = 0;
                    }
                } else {
                    self.at += 1;
                }
            }
            self.buffer |= byte << (24 - self.count);
            self.count += 8;
        }
    }

    pub(super) fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        self.fill();
        let value = self.buffer >> (32 - n);
        self.buffer <<= n;
        self.count -= n;
        value
    }

    pub(super) fn bit(&mut self) -> u32 {
        self.bits(1)
    }

    pub(super) fn decode(&mut self, table: &Huffman) -> Result<u8, Error> {
        self.fill();
        let (length, symbol) = table.fast[(self.buffer >> (32 - FAST_BITS)) as usize];
        if length > 0 {
            self.buffer <<= length;
            self.count -= u32::from(length);
            return Ok(symbol);
        }
        let mut code = 0i32;
        for length in 1..=16usize {
            code = (code << 1) | self.bit() as i32;
            if code <= table.max_code[length] {
                let index = (code + table.offset[length]) as usize;
                return table.symbols.get(index).copied().ok_or(Error::Damaged);
            }
        }
        Err(Error::Damaged)
    }

    /// A `size`-bit value, sign-extended as JPEG does.
    pub(super) fn receive(&mut self, size: u32) -> i32 {
        if size == 0 {
            return 0;
        }
        let value = self.bits(size) as i32;
        if value < 1 << (size - 1) {
            value - (1 << size) + 1
        } else {
            value
        }
    }

    /// Skips to the next restart marker and past it.
    pub(super) fn restart(&mut self) {
        self.buffer = 0;
        self.count = 0;
        self.marker = false;
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            self.at += 1;
        }
    }

    /// Where the next marker starts.
    pub(super) fn end(&self) -> usize {
        let mut at = self.at;
        while at + 1 < self.data.len()
            && !(self.data[at] == 0xFF && self.data[at + 1] != 0 && self.data[at + 1] != 0xFF)
        {
            at += 1;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huffman_tables_decode_canonical_codes() {
        let mut counts = [0u8; 16];
        counts[1] = 2;
        counts[2] = 1;
        let table = Huffman::new(&counts, vec![7, 8, 9]).unwrap();
        let data = [0b0001_1000u8, 0];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.decode(&table).unwrap(), 7);
        assert_eq!(bits.decode(&table).unwrap(), 8);
        assert_eq!(bits.decode(&table).unwrap(), 9);
    }

    #[test]
    fn values_sign_extend() {
        let data = [0b0110_0000u8, 0];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.receive(2), -2);
        assert_eq!(bits.receive(2), 2);
    }

    #[test]
    fn an_undefined_table_decodes_nothing() {
        let data = [0u8; 4];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.decode(&Huffman::undefined()), Err(Error::Damaged));
    }
}
