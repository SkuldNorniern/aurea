//! The bits of a unit.

use alloc::vec::Vec;

use crate::Error;

/// Zeros behind the bytes, so that reads need no other way at the end.
const AFTER: usize = 8;

/// The bytes of a unit after its header, without those that keep start codes out of it.
#[derive(Debug, Default)]
pub(crate) struct Payload {
    bytes: Vec<u8>,
    /// Without the zeros at the end.
    len: usize,
}

impl Payload {
    /// `head` tells how many bytes its header has.
    pub(crate) fn new(unit: &[u8], head: usize) -> Result<Self, Error> {
        let mut rest = unit.get(head..).unwrap_or_default();
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(rest.len() + AFTER)
            .map_err(|_| Error::TooLarge)?;
        while let Some(at) = next_escape(rest) {
            bytes.extend_from_slice(&rest[..at]);
            rest = &rest[at + 1..];
        }
        bytes.extend_from_slice(rest);
        while bytes.last() == Some(&0) {
            bytes.pop();
        }
        let len = bytes.len();
        bytes.extend_from_slice(&[0; AFTER]);
        Ok(Self { bytes, len })
    }

    pub(crate) fn bits(&self) -> Bits<'_> {
        let last = self.len.checked_sub(1).map_or(0, |last| self.bytes[last]);
        Bits {
            bytes: &self.bytes,
            at: 0,
            end: (8 * self.len).saturating_sub(1 + last.trailing_zeros() as usize % 8),
        }
    }

    /// Its bytes from a place on, with zeros after them.
    pub(crate) fn from(&self, at: usize) -> &[u8] {
        self.bytes.get(at..).unwrap_or_default()
    }
}

/// Where the next 3 is that follows two zeros.
fn next_escape(bytes: &[u8]) -> Option<usize> {
    let mut at = 2;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            // none of the next two can end one
            4.. | 1 | 2 => at += 3,
            0 => at += 1,
            3 if bytes[at - 2..at] == [0, 0] => return Some(at),
            3 => at += 3,
        }
    }
    None
}

/// Reads bits, the highest of each byte first. Zeros come after the end.
#[derive(Clone, Debug)]
pub(crate) struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    /// Where the bit is that ends the unit.
    end: usize,
}

impl<'a> Bits<'a> {
    /// All bits of some bytes.
    pub(crate) const fn over(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            end: 8 * bytes.len(),
        }
    }

    /// The next 32, without passing them.
    #[inline(always)]
    pub(crate) fn peek(&self) -> u32 {
        let bytes = self.bytes.get(self.at / 8..).unwrap_or_default();
        let bytes = bytes.first_chunk().copied().unwrap_or_default();
        ((u64::from_be_bytes(bytes) << (self.at % 8)) >> 32) as u32
    }

    #[inline(always)]
    pub(crate) fn skip(&mut self, count: u32) {
        self.at += count as usize;
    }

    /// `count` bits, from 1 to 32.
    #[inline(always)]
    pub(crate) fn bits(&mut self, count: u32) -> u32 {
        let value = self.peek() >> (32 - count);
        self.skip(count);
        value
    }

    #[inline(always)]
    pub(crate) fn flag(&mut self) -> bool {
        self.bits(1) == 1
    }

    /// A value with as many zeros before it as it has bits after the first.
    #[inline(always)]
    pub(crate) fn long(&mut self) -> u32 {
        let next = self.peek();
        let zeros = next.leading_zeros();
        if zeros < 16 {
            self.skip(2 * zeros + 1);
            return (next >> (31 - 2 * zeros)) - 1;
        }
        // the highest ones have 32
        self.skip(zeros + 1);
        let rest = if zeros == 0 { 0 } else { self.bits(zeros) };
        (1_u32.checked_shl(zeros).unwrap_or(0))
            .wrapping_sub(1)
            .wrapping_add(rest)
    }

    /// The same, from 0 to 1, -1, 2, -2 and so on.
    #[inline(always)]
    pub(crate) fn signed(&mut self) -> i32 {
        let value = self.long();
        let half = value.div_ceil(2) as i32;
        if value % 2 == 1 { half } else { -half }
    }

    /// [`long`](Self::long) up to `most`.
    pub(crate) fn up_to(&mut self, most: u32) -> Result<u32, Error> {
        let value = self.long();
        if value > most {
            return Err(Error::Damaged);
        }
        Ok(value)
    }

    /// [`signed`](Self::signed) that is no further from 0 than `most`.
    pub(crate) fn within(&mut self, most: i32) -> Result<i32, Error> {
        let value = self.signed();
        if value.unsigned_abs() > most.unsigned_abs() {
            return Err(Error::Damaged);
        }
        Ok(value)
    }

    /// Whether there is more than what ends the unit.
    #[inline(always)]
    pub(crate) fn is_more(&self) -> bool {
        self.at < self.end
    }

    /// [`Error::Damaged`] when more was read than there is.
    #[inline(always)]
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.at > self.end {
            return Err(Error::Damaged);
        }
        Ok(())
    }

    /// The next whole byte, as its place.
    pub(crate) fn byte(&self) -> usize {
        self.at.div_ceil(8)
    }

    /// Goes on with the next whole byte.
    pub(crate) fn align(&mut self) {
        self.at = 8 * self.byte();
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    #[test]
    fn values_come_back_and_the_end_is_known() {
        // 0, 1, -1, 2, then the bit that ends it
        let unit = [0x65, 0b1010_0110, 0b0100_1000];
        let payload = Payload::new(&unit, 1).unwrap();
        let mut bits = payload.bits();
        assert_eq!(bits.long(), 0);
        assert_eq!([bits.signed(), bits.signed()], [1, -1]);
        assert!(bits.is_more());
        assert_eq!(bits.long(), 3);
        assert!(!bits.is_more() && bits.check().is_ok());
        bits.skip(2);
        assert!(bits.check().is_err());
    }

    #[test]
    fn threes_after_two_zeros_are_left_out() {
        let unit = [0x65, 0, 0, 3, 1, 0, 0, 3, 0, 0, 3, 3, 0, 3, 9, 0, 0];
        let payload = Payload::new(&unit, 1).unwrap();
        assert_eq!(payload.len, 11);
        assert_eq!(
            payload.from(0),
            [vec![0, 0, 1, 0, 0, 0, 0, 3, 0, 3, 9], vec![0; AFTER]].concat()
        );
    }
}
