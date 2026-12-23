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
