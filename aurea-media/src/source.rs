//! Where a file's bytes come from.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::Error;

/// The largest packet taken: raw frames of 16383 pixels a side do not come near it.
pub(crate) const MAX_PACKET: u64 = 64 << 20;

/// The bytes of a file, read from any place.
pub trait Source {
    /// Reads the bytes from `at` into `out`, and gives how many there were: fewer than asked only
    /// at the end of the file.
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error>;
}

impl<S: Source> Source for &mut S {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error> {
        (**self).read_at(at, out)
    }
}

impl Source for &[u8] {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error> {
        let rest = usize::try_from(at)
            .ok()
            .and_then(|at| self.get(at..))
            .unwrap_or(&[]);
        let len = rest.len().min(out.len());
        out[..len].copy_from_slice(&rest[..len]);
        Ok(len)
    }
}

impl Source for Vec<u8> {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error> {
        (&self[..]).read_at(at, out)
    }
}

impl Source for Arc<[u8]> {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error> {
        (&self[..]).read_at(at, out)
    }
}

/// Reads `len` bytes at `at` into `out`, or gives `false` when the file ends before.
pub(crate) fn load(
    source: &mut impl Source,
    at: u64,
    len: u64,
    most: u64,
    out: &mut Vec<u8>,
) -> Result<bool, Error> {
    if len > most {
        return Err(Error::TooLarge);
    }
    let len = usize::try_from(len).map_err(|_| Error::TooLarge)?;
    out.clear();
    out.try_reserve(len).map_err(|_| Error::TooLarge)?;
    out.resize(len, 0);
    Ok(source.read_at(at, out)? == len)
}

/// How many bytes there are.
pub(crate) fn len_of(source: &mut impl Source) -> Result<u64, Error> {
    let mut is_inside = |at: u64| Ok(source.read_at(at, &mut [0])? == 1);
    let (mut low, mut high) = (0, 1 << 16);
    while high < 1 << 62 && is_inside(high)? {
        (low, high) = (high, high * 2);
    }
    // `low` is inside unless it is 0
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if is_inside(middle)? {
            low = middle;
        } else {
            high = middle;
        }
    }
    Ok(if is_inside(low)? { high } else { 0 })
}

/// The length of the ID3 tag that some programs put before a file.
pub(crate) fn tag_len(source: &mut impl Source) -> Result<u64, Error> {
    let mut head = [0; 10];
    let read = source.read_at(0, &mut head)?;
    if read < head.len() || !head.starts_with(b"ID3") {
        return Ok(0);
    }
    // seven bits in each byte
    let len = head[6..]
        .iter()
        .fold(0, |len, byte| len << 7 | u64::from(byte & 0x7F));
    let footer = if head[5] & 0x10 == 0 { 0 } else { 10 };
    Ok(10 + len + footer)
}
