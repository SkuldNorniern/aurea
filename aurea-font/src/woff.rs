//! WOFF 1.0 to a plain sfnt font file. Tables are zlib streams or stored as is.

use alloc::vec::Vec;
use core::{error, fmt};

use aurea_compress::zlib::{MAX_RATIO, inflate};

use crate::data::Data;

const HEADER: usize = 44;
const ENTRY: usize = 20;
const RECORD: usize = 16;

/// Why bytes did not decode as WOFF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WoffError {
    /// Not a WOFF 1.0 file.
    NotWoff,
    /// Cut short, or a table too big for its packed bytes or inflating to the wrong size.
    Damaged,
    /// Too big to allocate.
    TooLarge,
}

impl fmt::Display for WoffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotWoff => "not a WOFF file",
            Self::Damaged => "WOFF file is damaged",
            Self::TooLarge => "WOFF file is too large",
        })
    }
}

impl error::Error for WoffError {}

/// Whether `bytes` start with the WOFF 1.0 signature `wOFF`. WOFF 2 does not match.
///
/// ```
/// use aurea_font::woff::is_woff;
///
/// assert!(is_woff(b"wOFF\x00\x01\x00\x00"));
/// assert!(!is_woff(b"wOF2\x00\x01\x00\x00"));
/// assert!(!is_woff(&[0x00, 0x01, 0x00, 0x00]));
/// ```
pub fn is_woff(bytes: &[u8]) -> bool {
    bytes.starts_with(b"wOFF")
}

/// The font inside a WOFF 1.0 file, as `.ttf` or `.otf` bytes. Each table is inflated and laid
/// out as a plain sfnt, ready for [`Font::from_index`](crate::Font::from_index).
///
/// ```
/// use aurea_font::{Font, woff};
///
/// fn glyph_count(bytes: &[u8]) -> Option<u16> {
///     let sfnt = if woff::is_woff(bytes) {
///         woff::decode(bytes).ok()?
///     } else {
///         bytes.to_vec()
///     };
///     let font = Font::from_index(&sfnt, 0).ok()?;
///     font.maxp().map(|maxp| maxp.glyph_count())
/// }
/// ```
pub fn decode(bytes: &[u8]) -> Result<Vec<u8>, WoffError> {
    if !is_woff(bytes) {
        return Err(WoffError::NotWoff);
    }
    let d = Data::new(bytes);
    let damaged = WoffError::Damaged;
    let flavor = d.tag(4).ok_or(damaged)?;
    let count = d.u16_usize(12).ok_or(damaged)?;
    let entries = d.slice(HEADER, count * ENTRY).ok_or(damaged)?;

    // size first, one allocation. a table can't claim more than its packed bytes inflate to
    let mut size = 12 + count * RECORD;
    for i in 0..count {
        let packed = entries.offset32(i * ENTRY + 8).ok_or(damaged)?;
        let length = entries.offset32(i * ENTRY + 12).ok_or(damaged)?;
        if length > packed.saturating_mul(MAX_RATIO) {
            return Err(damaged);
        }
        size = size
            .checked_add(length.next_multiple_of(4))
            .ok_or(WoffError::TooLarge)?;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|_| WoffError::TooLarge)?;
    out.extend_from_slice(&flavor);
    out.extend_from_slice(&u16::try_from(count).map_err(|_| damaged)?.to_be_bytes());
    out.extend_from_slice(&search_fields(count));
    out.resize(12 + count * RECORD, 0);

    let mut table = Vec::new();
    for i in 0..count {
        let e = entries.from(i * ENTRY).ok_or(damaged)?;
        let tag = e.tag(0).ok_or(damaged)?;
        let offset = e.offset32(4).ok_or(damaged)?;
        let packed = e.offset32(8).ok_or(damaged)?;
        let length = e.offset32(12).ok_or(damaged)?;
        let checksum = e.u32(16).ok_or(damaged)?;
        let stream = d.slice(offset, packed).ok_or(damaged)?.bytes();
        let at = out.len();
        if packed == length {
            out.extend_from_slice(stream);
        } else if packed < length && length <= packed.saturating_mul(MAX_RATIO) {
            inflate(stream, length, &mut table).map_err(|_| damaged)?;
            out.extend_from_slice(&table);
        } else {
            return Err(damaged);
        }
        out.resize(at + length.next_multiple_of(4), 0);
        let record = 12 + i * RECORD;
        let at = u32::try_from(at).map_err(|_| WoffError::TooLarge)?;
        let length = u32::try_from(length).map_err(|_| damaged)?;
        out[record..record + 4].copy_from_slice(&tag);
        out[record + 4..record + 8].copy_from_slice(&checksum.to_be_bytes());
        out[record + 8..record + 12].copy_from_slice(&at.to_be_bytes());
        out[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
    }
    Ok(out)
}

/// searchRange, entrySelector and rangeShift for `count` tables.
fn search_fields(count: usize) -> [u8; 6] {
    let mut selector = 0u16;
    while (2usize << selector) <= count {
        selector += 1;
    }
    let range = (1u16 << selector).saturating_mul(16);
    let count = u16::try_from(count).unwrap_or(u16::MAX);
    let shift = count.saturating_mul(16).saturating_sub(range);
    let [r0, r1] = range.to_be_bytes();
    let [e0, e1] = selector.to_be_bytes();
    let [s0, s1] = shift.to_be_bytes();
    [r0, r1, e0, e1, s0, s1]
}

#[cfg(test)]
mod tests {
    use super::{WoffError, decode, search_fields};
    use crate::Font;
    use crate::samples::TUFFY;
    use core::str::from_utf8;

    const TUFFY_WOFF: &[u8] = include_bytes!("../../aurea-render/fonts/Tuffy.woff");

    /// Every table comes back as the TrueType file has it. In `head` the WOFF tool rewrote the
    /// checksum adjustment and the modified date.
    #[test]
    fn decodes_to_the_same_tables() {
        let bytes = decode(TUFFY_WOFF).expect("decodes");
        let ours = Font::from_index(&bytes, 0).expect("a font");
        let original = Font::from_index(TUFFY, 0).expect("Tuffy");
        for tag in [
            *b"cmap", *b"glyf", *b"loca", *b"hmtx", *b"hhea", *b"maxp", *b"name", *b"post",
        ] {
            assert_eq!(
                ours.table(tag).map(|t| t.bytes()),
                original.table(tag).map(|t| t.bytes()),
                "{}",
                from_utf8(&tag).unwrap_or("?")
            );
        }
        let head = |f: &Font| {
            let mut h = f.table(*b"head").expect("head").bytes().to_vec();
            h[8..12].fill(0);
            h[28..36].fill(0);
            h
        };
        assert_eq!(head(&ours), head(&original));
        assert_eq!(bytes.len() % 4, 0);
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        assert_eq!(decode(TUFFY), Err(WoffError::NotWoff));
        for cut in [4, 20, 44, 60, 200, TUFFY_WOFF.len() / 2] {
            assert_eq!(
                decode(&TUFFY_WOFF[..cut]),
                Err(WoffError::Damaged),
                "cut at {cut}"
            );
        }
        let mut wrong = TUFFY_WOFF.to_vec();
        let last = wrong.len() - 10;
        wrong[last] ^= 0xff;
        let _ = decode(&wrong);
        // the first table claims 4 GB
        let mut huge = TUFFY_WOFF.to_vec();
        huge[44 + 12..44 + 16].copy_from_slice(&[0xff; 4]);
        assert_eq!(decode(&huge), Err(WoffError::Damaged));
    }

    #[test]
    fn search_fields_follow_the_spec() {
        assert_eq!(search_fields(17), [1, 0, 0, 4, 0, 16]);
        assert_eq!(search_fields(1), [0, 16, 0, 0, 0, 0]);
    }
}
