//! What containers tell of AV1.

use alloc::vec::Vec;

/// The units in an `av1C` box, which a WebM file has too.
pub(crate) fn header(config: &[u8]) -> Option<Vec<u8>> {
    /// The first version, behind a bit that is always set.
    const VERSION: u8 = 0x81;
    let (fields, units) = config.split_at_checked(4)?;
    (fields[0] == VERSION).then(|| units.to_vec())
}

/// Whether the packet that starts with `first` holds a key frame. A sequence header comes before
/// those.
pub(crate) fn is_key(first: u8) -> bool {
    const SEQUENCE: u8 = 1;
    first >> 3 & 0xF == SEQUENCE
}
