//! Telling a WMF or EMF apart by its first bytes.

use crate::Format;

/// A placeable WMF, a plain WMF header, or an `EMR_HEADER` with its " EMF" signature.
pub(crate) fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        return Some(Format::Wmf);
    }
    let word = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    if matches!(word(0), Some(1 | 2))
        && word(2) == Some(9)
        && matches!(word(4), Some(0x0100 | 0x0300))
    {
        return Some(Format::Wmf);
    }
    if bytes.starts_with(&[1, 0, 0, 0]) && bytes.get(40..44) == Some(b" EMF") {
        return Some(Format::Emf);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emf_header() -> [u8; 44] {
        let mut b = [0u8; 44];
        b[0] = 1;
        b[40..].copy_from_slice(b" EMF");
        b
    }

    #[test]
    fn names_the_three_signatures() {
        assert_eq!(sniff(&emf_header()), Some(Format::Emf));
        assert_eq!(sniff(&[0xD7, 0xCD, 0xC6, 0x9A, 0]), Some(Format::Wmf));
        assert_eq!(sniff(&[2, 0, 9, 0, 0, 3]), Some(Format::Wmf));
        assert_eq!(sniff(&[1, 0, 0, 0, 0, 0]), None);
    }

    #[cfg(not(feature = "metafile"))]
    #[test]
    fn decode_is_unsupported_without_the_feature() {
        use crate::{Error, Limits, decode};
        assert_eq!(
            decode(&emf_header(), &Limits::default()),
            Err(Error::Unsupported)
        );
    }
}
