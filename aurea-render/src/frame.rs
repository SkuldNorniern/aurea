//! What a frame comes to: the pixels a renderer produced, and whether the frame reached its target.

use core::mem::size_of_val;
use core::slice;

use aurea_raster::geometry::size::Size;

/// A renderer's finished pixels, borrowed from it. Each pixel is a `u32` as `0xAARRGGBB`, row
/// after row, `width` pixels per row.
///
/// ```
/// use aurea_render::FrameOutput;
///
/// let words = [0xFF11_2233u32, 0xFF44_5566, 0xFF77_8899, 0xFFAA_BBCC];
/// let frame = FrameOutput::new(&words, (2, 2)).expect("a 2 by 2 frame");
/// assert_eq!((frame.width, frame.height), (2, 2));
/// assert_eq!(frame.size(), 16);
/// assert_eq!(frame.words()[3], 0xFFAA_BBCC);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct FrameOutput<'a> {
    pixels: *const u8,
    size: usize,
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    words: &'a [u32],
}

impl<'a> FrameOutput<'a> {
    /// Borrows packed `0xAARRGGBB` pixels, exactly as many as `size` holds.
    ///
    /// ```compile_fail
    /// use aurea_render::FrameOutput;
    /// let frame = {
    ///     let pixels = vec![0u32];
    ///     FrameOutput::new(&pixels, (1, 1)).unwrap()
    /// };
    /// let _ = frame.bytes();
    /// ```
    pub fn new(words: &'a [u32], size: impl Into<Size<u32>>) -> Option<Self> {
        let Size { width, height } = size.into();
        let count = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?;
        if count == 0 || words.len() != count {
            return None;
        }
        Some(Self {
            pixels: words.as_ptr().cast(),
            size: size_of_val(words),
            width,
            height,
            words,
        })
    }
    /// Start of the pixel data.
    #[deprecated(since = "0.2.0", note = "use `bytes` or `words`")]
    pub fn pixels(&self) -> *const u8 {
        self.pixels
    }
    /// Length of the pixel data in bytes.
    pub fn size(&self) -> usize {
        self.size
    }
    /// The pixel bytes.
    pub fn bytes(&self) -> &'a [u8] {
        // SAFETY: these are all bytes of `words`, borrowed as long as that is
        unsafe { slice::from_raw_parts(self.words.as_ptr().cast(), size_of_val(self.words)) }
    }

    /// The borrowed ARGB words, without conversion or allocation.
    pub fn words(&self) -> &'a [u32] {
        self.words
    }
}

/// What [`Renderer::end_frame`](crate::Renderer::end_frame) did with the frame, so whoever drives
/// the renderer knows whether to try again.
///
/// ```
/// use aurea_render::FrameOutcome;
///
/// // draw the frame again only when the target asked for it
/// let again = |outcome| matches!(outcome, FrameOutcome::Retry | FrameOutcome::Recreate);
/// assert!(again(FrameOutcome::Retry));
/// assert!(!again(FrameOutcome::Unchanged));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameOutcome {
    /// New pixels are on their way to the target.
    Presented,
    /// Nothing changed since the last frame; what the target shows is still right.
    Unchanged,
    /// The target could not take a frame now (out of date, timed out, hidden).
    Retry,
    /// The target is gone and the renderer must be made again before it can present.
    Recreate,
    /// The target has no size.
    Suspended,
}

impl FrameOutcome {
    /// Whether the frame still has to be drawn later.
    pub fn needs_redraw(self) -> bool {
        matches!(self, Self::Retry | Self::Recreate | Self::Suspended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr::null;

    #[test]
    fn pixels_are_borrowed_and_extents_are_checked() {
        let pixels = [0xFF11_2233u32];
        let frame = FrameOutput::new(&pixels, (1, 1)).expect("frame");
        assert_eq!(frame.words().as_ptr(), pixels.as_ptr());
        assert_eq!(frame.bytes(), pixels[0].to_ne_bytes());
        assert!(FrameOutput::new(&pixels, (2, 1)).is_none());
        assert!(FrameOutput::new(&pixels, (u32::MAX, u32::MAX)).is_none());
        assert!(FrameOutput::new(&[], (0, 0)).is_none());
    }

    #[test]
    fn presentation_metadata_cannot_invalidate_safe_pixel_access() {
        let pixels = [123u32];
        let mut frame = FrameOutput::new(&pixels, (1, 1)).expect("frame");
        frame.pixels = null();
        frame.size = usize::MAX;
        assert_eq!(frame.words(), &pixels);
        assert_eq!(frame.bytes(), pixels[0].to_ne_bytes());
    }
}
