//! The least-significant-bit-first reader that WebP's lossless bitstream uses.

use super::huffman::Peeked;
use crate::Error;
use crate::webp::wrap::Low;

/// The bits that are there after a look at the next ones.
pub(crate) const PEEKED: u32 = 57;

pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// The next bit to read, counted from the start of `data`.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// The next 57 bits or more, first bit in the least significant place, zeros past the end.
    #[inline(always)]
    pub(crate) fn peek(&self) -> u64 {
        let at = self.pos >> 3;
        let word = match self.data.get(at..).and_then(|rest| rest.first_chunk()) {
            Some(word) => u64::from_le_bytes(*word),
            None => self.last(at),
        };
        word >> (self.pos & 7)
    }

    #[cold]
    fn last(&self, at: usize) -> u64 {
        let rest = self.data.get(at..).unwrap_or_default();
        rest.iter()
            .rev()
            .fold(0, |word, &byte| word << 8 | u64::from(byte))
    }

    /// Goes on by `n` bits, of those [`peek`](Self::peek) gave.
    #[inline(always)]
    pub(crate) fn skip(&mut self, n: u32) -> Result<(), Error> {
        self.pos += n as usize;
        if self.pos > self.data.len() * 8 {
            return Err(Error::Damaged);
        }
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn peeked(&self) -> Peeked {
        Peeked {
            bits: self.peek(),
            used: 0,
        }
    }

    /// Goes on by what was used. [`Error::Damaged`] when that is more than there was.
    #[inline(always)]
    pub(crate) fn take(&mut self, peeked: &Peeked) -> Result<(), Error> {
        if peeked.used > PEEKED {
            return Err(Error::Damaged);
        }
        self.skip(peeked.used)
    }

    /// The next `n` bits (at most 32), first bit in the least significant place.
    pub(crate) fn bits(&mut self, n: u32) -> Result<u32, Error> {
        if n > 32 {
            return Err(Error::Damaged);
        }
        let value = self.peek() & ((1 << n) - 1);
        self.skip(n)?;
        Ok(value.low_u32())
    }

    pub(crate) fn bit(&mut self) -> Result<u32, Error> {
        self.bits(1)
    }
}
