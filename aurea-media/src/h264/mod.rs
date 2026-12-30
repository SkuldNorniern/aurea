//! H.264 as MP4 files hold it. This crate has no decoder for it: hand the units to one, such as
//! that of `aurea-video`.

mod size;

use alloc::vec::Vec;

use crate::Error;

/// How the packets of a track are cut, and the parameter sets a decoder needs before the first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bytes in the length before each unit.
    length: usize,
    sets: Vec<Vec<u8>>,
}

impl Config {
    /// Reads an `avcC` record.
    pub(crate) fn read(record: &[u8]) -> Result<Self, Error> {
        let (head, mut rest) = record.split_at_checked(5).ok_or(Error::Damaged)?;
        let length = usize::from(head[4] & 3) + 1;
        let mut sets = Vec::new();
        // the sequence sets, whose count shares its byte with set bits, then the picture sets
        for mask in [0x1F, 0xFF] {
            let (count, after) = rest.split_first().ok_or(Error::Damaged)?;
            rest = after;
            for _ in 0..count & mask {
                let (set, after) = split_unit(rest, 2).ok_or(Error::Damaged)?;
                sets.push(set.to_vec());
                rest = after;
            }
        }
        Ok(Self { length, sets })
    }

    /// For packets with a length of four bytes before each unit.
    pub(crate) fn of_units(sets: Vec<Vec<u8>>) -> Self {
        Self { length: 4, sets }
    }

    /// Width and height of the pictures, as the first set tells.
    pub(crate) fn size(&self) -> Option<(u32, u32)> {
        size::read(self.sets.first()?)
    }

    /// The sequence and picture parameter sets, as NAL units.
    pub fn sets(&self) -> &[Vec<u8>] {
        &self.sets
    }

    /// The NAL units of a packet, without their lengths. Ends at the first damaged one.
    pub fn units<'a>(&self, packet: &'a [u8]) -> Units<'a> {
        Units {
            length: self.length,
            rest: packet,
        }
    }
}

/// The NAL units of a packet, from [`Config::units`].
#[derive(Clone, Debug)]
pub struct Units<'a> {
    length: usize,
    rest: &'a [u8],
}

impl<'a> Iterator for Units<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let (unit, rest) = split_unit(self.rest, self.length)?;
        self.rest = rest;
        Some(unit)
    }
}

/// The unit whose length takes the first `length` bytes, and what follows it.
fn split_unit(bytes: &[u8], length: usize) -> Option<(&[u8], &[u8])> {
    let (len, rest) = bytes.split_at_checked(length)?;
    let len = len
        .iter()
        .fold(0_u64, |len, byte| len << 8 | u64::from(*byte));
    rest.split_at_checked(usize::try_from(len).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_and_units_come_without_their_lengths_and_a_cut_one_ends_them() {
        let record = [1, 66, 0, 30, 0xFD, 0xE1, 0, 2, 0x67, 7, 1, 0, 1, 0x68];
        let config = Config::read(&record).expect("a record");
        assert_eq!(config.sets(), [&[0x67, 7][..], &[0x68][..]]);
        let units: Vec<_> = config.units(&[0, 1, 9, 0, 2, 5, 6, 0, 9, 1]).collect();
        assert_eq!(units, [&[9][..], &[5, 6][..]]);
        assert_eq!(Config::read(&record[..12]), Err(Error::Damaged));
    }
}
