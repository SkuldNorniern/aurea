//! Bits of a packet, the first in the bottom of each byte.

use crate::Error;

#[derive(Clone, Debug)]
pub(super) struct Bits<'a> {
    data: &'a [u8],
    /// The next bit.
    at: usize,
}

impl<'a> Bits<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// The next 32 bits, zeros after the end.
    pub(super) fn peek(&self) -> u32 {
        let start = self.at / 8;
        let bytes = if let Some(bytes) = self.data.get(start..).and_then(<[u8]>::first_chunk) {
            *bytes
        } else {
            let mut bytes = [0; 8];
            let rest = self.data.get(start..).unwrap_or(&[]);
            bytes[..rest.len()].copy_from_slice(rest);
            bytes
        };
        let shifted = u64::from_le_bytes(bytes) >> (self.at % 8);
        let [a, b, c, d, ..] = shifted.to_le_bytes();
        u32::from_le_bytes([a, b, c, d])
    }

    pub(super) fn skip(&mut self, count: u32) {
        self.at = self.at.saturating_add(count as usize);
    }

    /// The next `count` bits as a number, up to 32.
    pub(super) fn take(&mut self, count: u32) -> u32 {
        let value = u64::from(self.peek()) & ((1 << count) - 1);
        self.skip(count);
        u32::try_from(value).unwrap_or(0)
    }

    /// As [`take`](Self::take), up to 8.
    pub(super) fn byte(&mut self, count: u32) -> u8 {
        self.take(count).to_le_bytes()[0]
    }

    /// As [`take`](Self::take), for a count or a place.
    pub(super) fn index(&mut self, count: u32) -> usize {
        self.take(count) as usize
    }

    pub(super) fn flag(&mut self) -> bool {
        self.take(1) == 1
    }

    /// Whether more was read than there is.
    pub(super) fn is_past_end(&self) -> bool {
        self.at > self.data.len() * 8
    }

    /// Fails when more was read than there is.
    pub(super) fn check(&self) -> Result<(), Error> {
        if self.is_past_end() {
            Err(Error::Damaged)
        } else {
            Ok(())
        }
    }
}
