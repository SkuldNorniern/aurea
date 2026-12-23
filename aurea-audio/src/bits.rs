//! Bits of a packet, the first in the top of each byte.

use crate::Error;

#[derive(Clone, Debug)]
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// The next bit.
    at: usize,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// The next 32 bits, zeros after the end.
    pub(crate) fn peek(&self) -> u32 {
        let start = self.at / 8;
        let bytes = if let Some(bytes) = self.data.get(start..).and_then(<[u8]>::first_chunk) {
            *bytes
        } else {
            let mut bytes = [0; 8];
            let rest = self.data.get(start..).unwrap_or(&[]);
            bytes[..rest.len()].copy_from_slice(rest);
            bytes
        };
        let shifted = u64::from_be_bytes(bytes) << (self.at % 8);
        let [a, b, c, d, ..] = shifted.to_be_bytes();
        u32::from_be_bytes([a, b, c, d])
    }

    pub(crate) fn skip(&mut self, count: usize) {
        self.at = self.at.saturating_add(count);
    }

    /// How many bits were read.
    pub(crate) fn place(&self) -> usize {
        self.at
    }

    /// Goes to the bit `place`.
    pub(crate) fn go(&mut self, place: usize) {
        self.at = place;
    }

    /// The next `count` bits as a number, 1 to 32.
    pub(crate) fn take(&mut self, count: u32) -> u32 {
        let value = self.peek() >> (32 - count);
        self.skip(count as usize);
        value
    }

    /// As [`take`](Self::take), up to 8.
    pub(crate) fn byte(&mut self, count: u32) -> u8 {
        self.take(count).to_le_bytes()[0]
    }

    /// As [`take`](Self::take), for a count or a place.
    pub(crate) fn index(&mut self, count: u32) -> usize {
        self.take(count) as usize
    }

    pub(crate) fn flag(&mut self) -> bool {
        self.take(1) == 1
    }

    /// Goes on at the next whole byte.
    pub(crate) fn align(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }

    /// Fails when more was read than there is.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.at <= self.data.len() * 8 {
            Ok(())
        } else {
            Err(Error::Damaged)
        }
    }
}
