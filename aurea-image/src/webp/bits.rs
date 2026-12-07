//! The least-significant-bit-first reader that WebP's lossless bitstream uses.

use crate::Error;
use crate::webp::wrap::Low;

pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// The next bit to read, counted from the start of `data`.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// The next `n` bits (at most 32), first bit in the least significant place.
    pub(crate) fn bits(&mut self, n: u32) -> Result<u32, Error> {
        if n > 32 || self.pos + n as usize > self.data.len() * 8 {
            return Err(Error::Damaged);
        }
        let mut value = 0u64;
        let mut done = 0u32;
        while done < n {
            let byte = self.data[self.pos >> 3];
            let offset = (self.pos & 7).low_u32();
            let take = (8 - offset).min(n - done);
            let chunk = (u32::from(byte) >> offset) & ((1u32 << take) - 1);
            value |= u64::from(chunk) << done;
            done += take;
            self.pos += take as usize;
        }
        // at most 32 bits were read
        Ok(value.low_u32())
    }

    pub(crate) fn bit(&mut self) -> Result<u32, Error> {
        self.bits(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_least_significant_bits_first() {
        let mut reader = BitReader::new(&[0b1010_0101, 0xFF]);
        assert_eq!(reader.bits(3), Ok(0b101));
        assert_eq!(reader.bits(5), Ok(0b10100));
        assert_eq!(reader.bits(8), Ok(0xFF));
        assert_eq!(reader.bit(), Err(Error::Damaged));
    }
}
