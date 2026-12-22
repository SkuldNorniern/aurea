//! Color glyph pictures, as the `sbix` and `CBDT` tables keep them.

/// A glyph's picture: a PNG drawn at `ppem` pixels per em, placed from the glyph's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ColorBitmap<'a> {
    /// The PNG file.
    pub png: &'a [u8],
    /// Pixels per em the picture was drawn for; scale it by the size wanted over this.
    pub ppem: u16,
    /// From the origin to the picture's left edge, in its pixels.
    pub left: i32,
    /// From the baseline up to the picture's top edge, in its pixels.
    pub top: i32,
}

/// Whether a strike of `size` serves `want` better than one of `have`: the smallest at least as
/// large, else the largest, since scaling down looks better than up.
pub(crate) fn better_strike(size: u16, have: u16, want: u16) -> bool {
    match (size >= want, have >= want) {
        (true, true) => size < have,
        (true, false) => true,
        (false, true) => false,
        (false, false) => size > have,
    }
}

/// The height in a PNG's header.
pub(crate) fn png_height(png: &[u8]) -> Option<u32> {
    let bytes = png.get(20..24)?;
    png.starts_with(b"\x89PNG")
        .then(|| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[cfg(test)]
mod tests {
    use super::better_strike;

    #[test]
    fn the_smallest_strike_at_least_as_large_wins_else_the_largest() {
        assert!(better_strike(40, 64, 32), "both large enough: the smaller");
        assert!(better_strike(40, 20, 32), "only it is large enough");
        assert!(!better_strike(20, 40, 32), "only the one held is");
        assert!(better_strike(20, 16, 32), "neither: the larger");
    }
}
