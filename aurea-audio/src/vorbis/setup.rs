//! The headers of a stream.

use alloc::vec::Vec;

use super::bits::Bits;
use super::book::{Book, width};
use super::floor::Floor;
use super::residue::Residue;
use crate::Error;

/// What the first header tells.
pub(super) struct Info {
    pub(super) channels: u8,
    pub(super) rate: u32,
    /// The samples of a short and of a long block, as powers of two.
    pub(super) sizes: [u32; 2],
}

impl Info {
    pub(super) fn read(header: &[u8]) -> Result<Self, Error> {
        let bits = &mut start(header, 1)?;
        let version = bits.take(32);
        let (channels, rate) = (bits.byte(8), bits.take(32));
        bits.skip(3 * 32);
        let sizes = [bits.take(4), bits.take(4)];
        let is_whole = bits.flag();
        bits.check()?;
        let is_allowed = (6..=13).contains(&sizes[0]) && (sizes[0]..=13).contains(&sizes[1]);
        if version != 0 || channels == 0 || rate == 0 || !is_allowed || !is_whole {
            return Err(Error::Damaged);
        }
        Ok(Self {
            channels,
            rate,
            sizes,
        })
    }
}

/// Channels that are decoded alike.
pub(super) struct Group {
    pub(super) floor: usize,
    pub(super) residue: usize,
}

pub(super) struct Mapping {
    /// The channels with the size and the angle of two.
    pub(super) couples: Vec<(usize, usize)>,
    /// The group of each channel.
    pub(super) groups_of: Vec<usize>,
    pub(super) groups: Vec<Group>,
}

pub(super) struct Mode {
    pub(super) is_long: bool,
    pub(super) mapping: usize,
}

pub(super) struct Setup {
    pub(super) books: Vec<Book>,
    pub(super) floors: Vec<Floor>,
    pub(super) residues: Vec<Residue>,
    pub(super) mappings: Vec<Mapping>,
    pub(super) modes: Vec<Mode>,
}

/// The bits of a header after its kind and name.
fn start(header: &[u8], kind: u8) -> Result<Bits<'_>, Error> {
    match header.split_first_chunk::<7>() {
        Some((start, rest)) if start[0] == kind && start[1..] == *b"vorbis" => Ok(Bits::new(rest)),
        _ => Err(Error::Damaged),
    }
}

impl Setup {
    pub(super) fn read(header: &[u8], channels: usize) -> Result<Self, Error> {
        let bits = &mut start(header, 5)?;
        let mut books = Vec::new();
        for _ in 0..=bits.take(8) {
            books.push(Book::read(bits)?);
        }
        // a place for times that nothing uses
        for _ in 0..=bits.take(6) {
            bits.skip(16);
        }
        let mut floors = Vec::new();
        for _ in 0..=bits.take(6) {
            floors.push(Floor::read(bits, &books)?);
        }
        let mut residues = Vec::new();
        for _ in 0..=bits.take(6) {
            residues.push(Residue::read(bits, &books)?);
        }
        let mut mappings = Vec::new();
        for _ in 0..=bits.take(6) {
            let mapping = Mapping::read(bits, channels)?;
            let is_known =
                |group: &Group| group.floor < floors.len() && group.residue < residues.len();
            if !mapping.groups.iter().all(is_known) {
                return Err(Error::Damaged);
            }
            mappings.push(mapping);
        }
        let mut modes = Vec::new();
        for _ in 0..=bits.take(6) {
            let is_long = bits.flag();
            let kinds = bits.take(32);
            let mapping = bits.index(8);
            if kinds != 0 || mapping >= mappings.len() {
                return Err(Error::Damaged);
            }
            modes.push(Mode { is_long, mapping });
        }
        let is_whole = bits.flag();
        bits.check()?;
        if !is_whole {
            return Err(Error::Damaged);
        }
        Ok(Self {
            books,
            floors,
            residues,
            mappings,
            modes,
        })
    }
}

impl Mapping {
    fn read(bits: &mut Bits<'_>, channels: usize) -> Result<Self, Error> {
        if bits.take(16) != 0 {
            return Err(Error::Damaged);
        }
        let groups = if bits.flag() { bits.index(4) + 1 } else { 1 };
        let mut couples = Vec::new();
        if bits.flag() {
            let width = width(channels - 1);
            for _ in 0..=bits.take(8) {
                let (size, angle) = (bits.index(width), bits.index(width));
                if size == angle || size.max(angle) >= channels {
                    return Err(Error::Damaged);
                }
                couples.push((size, angle));
            }
        }
        if bits.take(2) != 0 {
            return Err(Error::Damaged);
        }
        let mut groups_of = Vec::new();
        for _ in 0..channels {
            let group = if groups > 1 { bits.index(4) } else { 0 };
            if group >= groups {
                return Err(Error::Damaged);
            }
            groups_of.push(group);
        }
        let groups = (0..groups).map(|_| {
            bits.skip(8);
            Group {
                floor: bits.index(8),
                residue: bits.index(8),
            }
        });
        Ok(Self {
            groups: groups.collect(),
            couples,
            groups_of,
        })
    }
}
