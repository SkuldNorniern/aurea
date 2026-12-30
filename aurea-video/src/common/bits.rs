//! Bits of a header, the highest of each byte first.

use crate::Error;

pub(crate) struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub(crate) fn flag(&mut self) -> Result<bool, Error> {
        let byte = self.data.get(self.at / 8).ok_or(Error::Damaged)?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Ok(bit == 1)
    }

    /// `count` bits, 32 at most.
    pub(crate) fn bits(&mut self, count: u32) -> Result<u32, Error> {
        let mut value = 0;
        for _ in 0..count {
            value = value << 1 | u32::from(self.flag()?);
        }
        Ok(value)
    }

    /// `count` bits, 8 at most.
    pub(crate) fn byte(&mut self, count: u32) -> Result<u8, Error> {
        Ok(self.bits(count)?.to_le_bytes()[0])
    }

    pub(crate) fn skip(&mut self, count: usize) {
        self.at += count;
    }

    /// `count` bits, 8 at most, the highest of them the sign.
    pub(crate) fn signed(&mut self, count: u32) -> Result<i16, Error> {
        let value = i16::from(self.byte(count)?);
        let sign = 1 << (count - 1);
        Ok((value & (sign - 1)) - (value & sign))
    }

    /// `count` bits, 8 at most, then the sign.
    pub(crate) fn sized(&mut self, count: u32) -> Result<i16, Error> {
        let value = i16::from(self.byte(count)?);
        Ok(if self.flag()? { -value } else { value })
    }

    /// A value below `end`, in as few bits as it takes.
    pub(crate) fn below(&mut self, end: u32) -> Result<u32, Error> {
        let width = 32 - end.leading_zeros();
        let short = (1 << width) - end;
        let value = self.bits(width - 1)?;
        if value < short {
            return Ok(value);
        }
        Ok((value << 1) - short + u32::from(self.flag()?))
    }

    /// Passes a value behind as many zeros as it has bits.
    pub(crate) fn skip_long(&mut self) -> Result<(), Error> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
        }
        if zeros < 32 {
            self.skip(zeros);
        }
        Ok(())
    }

    /// The bytes read so far, the last one maybe in part.
    pub(crate) fn bytes(&self) -> usize {
        self.at.div_ceil(8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_below_an_end_take_the_fewest_bits() {
        // 0, 1, 2 of three: 0, 10, 11
        let mut bits = Bits::new(&[0b0101_1000]);
        let read = [(); 3].map(|()| bits.below(3).unwrap());
        assert_eq!((read, bits.at), ([0, 1, 2], 5));
        // nothing to tell apart
        assert_eq!((bits.below(1).unwrap(), bits.at), (0, 5));
    }

    #[test]
    fn the_highest_bit_is_the_sign() {
        assert_eq!(Bits::new(&[0b1111_1110]).signed(7).unwrap(), -1);
        assert_eq!(Bits::new(&[0b0111_1110]).signed(7).unwrap(), 63);
        assert_eq!(Bits::new(&[0b1000_0000]).signed(7).unwrap(), -64);
    }
}
