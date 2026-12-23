//! Boxes: a length, a name of four bytes, and data that may be boxes again.

use crate::Error;

pub(super) type Name = [u8; 4];

/// The most bytes a box takes before its data.
pub(super) const HEADER: usize = 16;

/// The start of a box: its name, the bytes its start took, and those of all of it, `None` when it
/// goes on to the end of what it is in.
pub(super) fn header(bytes: &[u8]) -> Option<(Name, usize, Option<u64>)> {
    let len = u32::from_be_bytes(*bytes.first_chunk()?);
    let name = *bytes.get(4..)?.first_chunk()?;
    let (used, len) = match len {
        0 => return Some((name, 8, None)),
        1 => (16, u64::from_be_bytes(*bytes.get(8..)?.first_chunk()?)),
        len => (8, u64::from(len)),
    };
    (len >= used as u64).then_some((name, used, Some(len)))
}

/// The boxes in the data of another, up to the first damaged one.
pub(super) struct Boxes<'a>(pub(super) &'a [u8]);

impl<'a> Iterator for Boxes<'a> {
    type Item = (Name, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (name, used, len) = header(self.0)?;
        let len = len.map_or(Some(self.0.len()), |len| usize::try_from(len).ok())?;
        let (whole, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some((name, &whole[used..]))
    }
}

/// The data of the first box called `name` in `data`.
pub(super) fn find<'a>(data: &'a [u8], name: &Name) -> Option<&'a [u8]> {
    let mut found = Boxes(data).filter(|(at, _)| at == name);
    found.next().map(|(_, data)| data)
}

/// As [`find`], through one box in the other.
pub(super) fn find_in<'a>(data: &'a [u8], path: &[&Name]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, name| find(data, name))
}

pub(super) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub(super) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub(super) fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

/// The entries, `N` bytes each, of a table whose count is at `at`.
pub(super) fn entries<const N: usize>(data: &[u8], at: usize) -> Result<&[[u8; N]], Error> {
    let count = u32_at(data, at).ok_or(Error::Damaged)?;
    let (entries, _) = data[at + 4..].as_chunks();
    let count = usize::try_from(count).map_err(|_| Error::TooLarge)?;
    entries.get(..count).ok_or(Error::Damaged)
}

/// The numbers of an entry.
pub(super) fn pair([a, b, c, d, e, f, g, h]: [u8; 8]) -> (u32, u32) {
    (
        u32::from_be_bytes([a, b, c, d]),
        u32::from_be_bytes([e, f, g, h]),
    )
}
