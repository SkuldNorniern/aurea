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
use alloc::boxed::Box;
use alloc::vec::Vec;

const FAST_BITS: u32 = 10;

/// A coefficient with the zeros before it.
#[derive(Clone, Copy, Default)]
pub(super) struct Whole {
    pub(super) value: i16,
    pub(super) zeros: u8,
    /// Bits it takes, 0 when it is not one.
    len: u8,
}

pub(super) struct Huffman {
    /// Lookup of the first `FAST_BITS` bits: (code length, symbol), length 0 if the code is longer.
    fast: Box<[(u8, u8); 1 << FAST_BITS]>,
    /// The same with the value that follows, where the bits hold all of it.
    whole: Box<[Whole; 1 << FAST_BITS]>,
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
            fast: Box::new([(0, 0); 1 << FAST_BITS]),
            whole: Box::new([Whole::default(); 1 << FAST_BITS]),
            max_code: [-1; 17],
            offset: [0; 17],
            symbols: Vec::new(),
        }
    }

    pub(super) fn new(counts: &[u8; 16], symbols: Vec<u8>) -> Result<Self, Error> {
        let mut table = Self {
            fast: Box::new([(0, 0); 1 << FAST_BITS]),
            whole: Box::new([Whole::default(); 1 << FAST_BITS]),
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
        table.find_whole();
        Ok(table)
    }

    fn find_whole(&mut self) {
        for (index, (whole, &(length, symbol))) in
            self.whole.iter_mut().zip(self.fast.iter()).enumerate()
        {
            let (length, size) = (u32::from(length), u32::from(symbol & 15));
            if length == 0 || size == 0 || length + size > FAST_BITS {
                continue;
            }
            let value = index >> (FAST_BITS - length - size) & ((1 << size) - 1);
            *whole = Whole {
                value: signed(value as u32, size) as i16,
                zeros: symbol >> 4,
                len: (length + size) as u8,
            };
        }
    }
}

impl Huffman {
    /// The length of the code that `bits` start with, longer than [`FAST_BITS`], and its symbol.
    #[cold]
    fn long(&self, bits: u64) -> Result<(u32, u8), Error> {
        for length in FAST_BITS + 1..=16 {
            let code = (bits >> (64 - length)) as i32;
            let at = length as usize;
            if code <= self.max_code[at] {
                let symbol = self.symbols.get((code + self.offset[at]) as usize);
                return symbol.map(|&symbol| (length, symbol)).ok_or(Error::Damaged);
            }
        }
        Err(Error::Damaged)
    }
}

/// What the `size` bits of `value` stand for: those that start with 0 are negative.
#[inline(always)]
fn signed(value: u32, size: u32) -> i32 {
    let value = value as i32;
    if value < 1 << (size - 1) {
        value - (1 << size) + 1
    } else {
        value
    }
}

#[derive(Clone)]
pub(super) struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    /// Bits to come from the top, zeros after `count` of them.
    buffer: u64,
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

    /// Makes sure of 32 bits, enough for a code and the value after it.
    #[inline(always)]
    fn fill(&mut self) {
        if self.count >= 32 {
            return;
        }
        // four bytes at once when none of them can be a marker
        let next = self.data.get(self.at..).and_then(|rest| rest.first_chunk());
        match next {
            Some(&next) if !self.marker && !next.contains(&0xFF) => {
                self.buffer |= u64::from(u32::from_be_bytes(next)) << (32 - self.count);
                self.count += 32;
                self.at += 4;
            }
            _ => *self = self.clone().filled_by_byte(),
        }
    }

    /// Takes all of it and gives it back, so that it can stay in registers elsewhere.
    #[cold]
    fn filled_by_byte(mut self) -> Self {
        while self.count < 32 {
            let byte = self.next_byte();
            self.buffer |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
        self
    }

    /// The next byte of the scan, 0 from a marker on.
    fn next_byte(&mut self) -> u8 {
        let Some(&byte) = self.data.get(self.at).filter(|_| !self.marker) else {
            return 0;
        };
        if byte != 0xFF {
            self.at += 1;
            return byte;
        }
        if self.data.get(self.at + 1).is_some_and(|&next| next != 0) {
            self.marker = true;
            return 0;
        }
        self.at += 2;
        byte
    }

    #[inline(always)]
    fn skip(&mut self, n: u32) {
        self.buffer <<= n;
        self.count -= n;
    }

    /// `n` bits, 16 at most.
    #[inline(always)]
    pub(super) fn bits(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.fill();
        }
        // in two steps, `n` can be 0
        let value = (self.buffer >> 32 >> (32 - n)) as u32;
        self.skip(n);
        value
    }

    pub(super) fn bit(&mut self) -> u32 {
        self.bits(1)
    }

    #[inline(always)]
    pub(super) fn decode(&mut self, table: &Huffman) -> Result<u8, Error> {
        self.fill();
        let (length, symbol) = table.fast[(self.buffer >> (64 - FAST_BITS)) as usize];
        if length > 0 {
            self.skip(length.into());
            return Ok(symbol);
        }
        let (length, symbol) = table.long(self.buffer)?;
        self.skip(length);
        Ok(symbol)
    }

    /// The next coefficient, when the table has all of it.
    #[inline(always)]
    pub(super) fn whole(&mut self, table: &Huffman) -> Option<Whole> {
        self.fill();
        let whole = table.whole[(self.buffer >> (64 - FAST_BITS)) as usize];
        self.skip(whole.len.into());
        (whole.len > 0).then_some(whole)
    }

    /// A `size`-bit value, sign-extended as JPEG does.
    #[inline(always)]
    pub(super) fn receive(&mut self, size: u32) -> i32 {
        if size == 0 {
            return 0;
        }
        signed(self.bits(size), size)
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
