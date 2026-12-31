//! H.264 and H.265, whose packets are cut into units. This crate has no decoder for them: hand the
//! units to one, such as those of `aurea-video`.

mod bits;
mod h264;
mod h265;

use alloc::vec::Vec;

use crate::{Codec, Error};

/// Which of them the units are of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    H264,
    H265,
}

/// What a unit is to the pictures of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    /// A part of a picture.
    Slice {
        is_first: bool,
        is_key: bool,
    },
    /// The set of parameters that others build on.
    Video,
    Sequence,
    Picture,
    /// Tells of the picture after it.
    Before,
    /// Belongs to the picture before it.
    After,
    /// Where a picture starts, with nothing else.
    Mark,
    /// Of no use.
    Nothing,
}

impl Format {
    pub(crate) fn kind(self, unit: &[u8]) -> Unit {
        match self {
            Self::H264 => h264::kind(unit),
            Self::H265 => h265::kind(unit),
        }
    }

    /// Width and height of the pictures of a sequence parameter set.
    pub(crate) fn size(self, set: &[u8]) -> Option<(u32, u32)> {
        match self {
            Self::H264 => h264::size(set),
            Self::H265 => h265::size(set),
        }
    }

    pub(crate) const fn codec(self, config: Config) -> Codec {
        match self {
            Self::H264 => Codec::H264(config),
            Self::H265 => Codec::H265(config),
        }
    }
}

/// How the packets of a track are cut, and the parameter sets a decoder needs before the first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bytes in the length before each unit.
    length: usize,
    sets: Vec<Vec<u8>>,
}

impl Config {
    /// Reads an `avcC` record.
    pub(crate) fn read_h264(record: &[u8]) -> Result<Self, Error> {
        let (head, mut rest) = record.split_at_checked(5).ok_or(Error::Damaged)?;
        let mut sets = Vec::new();
        // the sequence sets, whose count shares its byte with set bits, then the picture sets
        for mask in [0x1F, 0xFF] {
            let (count, after) = rest.split_first().ok_or(Error::Damaged)?;
            rest = read_sets(after, u16::from(count & mask), &mut sets)?;
        }
        let length = usize::from(head[4] & 3) + 1;
        Ok(Self { length, sets })
    }

    /// Reads an `hvcC` record.
    pub(crate) fn read_h265(record: &[u8]) -> Result<Self, Error> {
        let (head, mut rest) = record.split_at_checked(23).ok_or(Error::Damaged)?;
        let mut sets = Vec::new();
        for _ in 0..head[22] {
            // the type of the units, and how many
            let ([_, high, low], after) = rest.split_first_chunk().ok_or(Error::Damaged)?;
            rest = read_sets(after, u16::from_be_bytes([*high, *low]), &mut sets)?;
        }
        let length = usize::from(head[21] & 3) + 1;
        Ok(Self { length, sets })
    }

    /// For packets with a length of four bytes before each unit.
    pub(crate) fn of_units(sets: Vec<Vec<u8>>) -> Self {
        Self { length: 4, sets }
    }

    /// The parameter sets, as NAL units.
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

/// Reads `count` sets behind lengths of two bytes. Gives what follows them.
fn read_sets<'a>(
    mut rest: &'a [u8],
    count: u16,
    sets: &mut Vec<Vec<u8>>,
) -> Result<&'a [u8], Error> {
    for _ in 0..count {
        let (set, after) = split_unit(rest, 2).ok_or(Error::Damaged)?;
        sets.push(set.to_vec());
        rest = after;
    }
    Ok(rest)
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
    use alloc::vec;

    #[test]
    fn sets_and_units_come_without_their_lengths_and_a_cut_one_ends_them() {
        let record = [1, 66, 0, 30, 0xFD, 0xE1, 0, 2, 0x67, 7, 1, 0, 1, 0x68];
        let config = Config::read_h264(&record).expect("a record");
        assert_eq!(config.sets(), [&[0x67, 7][..], &[0x68][..]]);
        let units: Vec<_> = config.units(&[0, 1, 9, 0, 2, 5, 6, 0, 9, 1]).collect();
        assert_eq!(units, [&[9][..], &[5, 6][..]]);
        assert_eq!(Config::read_h264(&record[..12]), Err(Error::Damaged));
    }

    #[test]
    fn sets_of_h265_come_from_all_their_arrays() {
        let mut record = vec![0; 21];
        record.extend([
            0xFF, 2, 0xA0, 0, 1, 0, 2, 0x40, 1, 0x21, 0, 2, 0, 1, 0x42, 0, 1, 0x43,
        ]);
        let config = Config::read_h265(&record).expect("a record");
        assert_eq!(config.sets(), [&[0x40, 1][..], &[0x42], &[0x43]]);
        assert_eq!(config.length, 4);
        record.pop();
        assert_eq!(Config::read_h265(&record), Err(Error::Damaged));
    }
}
