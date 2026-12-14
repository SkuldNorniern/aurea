//! The canvas an animation is drawn on, shared by APNG and animated WebP: each frame is placed
//! at an offset, blended or copied, and disposed of before the next one.

use crate::{Error, Limits, filled};
use alloc::vec::Vec;

/// A frame's place on the canvas, in pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// What happens to a frame's area once it has been shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dispose {
    Keep,
    /// Cleared to transparent black.
    Background,
    /// Restored to what the canvas held before the frame.
    Previous,
}

pub(crate) struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    saved: Vec<u8>,
    pending: Option<(Rect, Dispose)>,
}

impl Canvas {
    /// A transparent black canvas, after the caps are checked.
    pub fn new(width: u32, height: u32, limits: &Limits) -> Result<Self, Error> {
        let len = limits.rgba_len(width, height)?;
        Ok(Self {
            width: width as usize,
            height: height as usize,
            pixels: filled(len, 0)?,
            saved: Vec::new(),
            pending: None,
        })
    }

    pub fn len(&self) -> usize {
        self.pixels.len()
    }

    /// Disposes of the previous frame, then draws `src`, a `rect.width` by `rect.height` RGBA8
    /// picture. With `blend` it goes over the canvas by alpha, otherwise it replaces the pixels.
    pub fn draw(
        &mut self,
        rect: Rect,
        src: &[u8],
        blend: bool,
        dispose: Dispose,
    ) -> Result<(), Error> {
        let inside = rect
            .x
            .checked_add(rect.width)
            .is_some_and(|end| end <= self.width)
            && rect
                .y
                .checked_add(rect.height)
                .is_some_and(|end| end <= self.height);
        if rect.width == 0
            || rect.height == 0
            || !inside
            || src.len() != rect.width * rect.height * 4
        {
            return Err(Error::Damaged);
        }
        self.dispose();
        if dispose == Dispose::Previous {
            self.saved.clear();
            self.saved
                .try_reserve_exact(src.len())
                .map_err(|_| Error::TooLarge)?;
            for row in 0..rect.height {
                let at = self.offset(rect, row);
                self.saved
                    .extend_from_slice(&self.pixels[at..at + rect.width * 4]);
            }
        }
        for (row, line) in src.chunks_exact(rect.width * 4).enumerate() {
            let at = self.offset(rect, row);
            let target = &mut self.pixels[at..at + line.len()];
            if blend {
                let (dst, _) = target.as_chunks_mut::<4>();
                let (src, _) = line.as_chunks::<4>();
                for (dst, src) in dst.iter_mut().zip(src) {
                    over(dst, src);
                }
            } else {
                target.copy_from_slice(line);
            }
        }
        self.pending = Some((rect, dispose));
        Ok(())
    }

    /// The canvas as it stands, copied for a frame.
    pub fn snapshot(&self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        out.try_reserve_exact(self.pixels.len())
            .map_err(|_| Error::TooLarge)?;
        out.extend_from_slice(&self.pixels);
        Ok(out)
    }

    fn offset(&self, rect: Rect, row: usize) -> usize {
        ((rect.y + row) * self.width + rect.x) * 4
    }

    fn dispose(&mut self) {
        let Some((rect, how)) = self.pending.take() else {
            return;
        };
        for row in 0..rect.height {
            let at = self.offset(rect, row);
            let target = &mut self.pixels[at..at + rect.width * 4];
            match how {
                Dispose::Keep => return,
                Dispose::Background => target.fill(0),
                Dispose::Previous => {
                    let from = row * rect.width * 4;
                    target.copy_from_slice(&self.saved[from..from + rect.width * 4]);
                }
            }
        }
    }
}

/// Checks that one more frame of `frame_bytes` fits, with `count` already held.
pub(crate) fn admit(limits: &Limits, count: usize, frame_bytes: usize) -> Result<(), Error> {
    if count >= limits.max_frames {
        return Err(Error::TooManyFrames);
    }
    if frame_bytes.saturating_mul(count + 1) > limits.max_total_bytes {
        return Err(Error::TooLarge);
    }
    Ok(())
}

/// The crate's loop count for a file that plays `plays` times, `0` being forever: repeats after
/// the first play, `Some(0)` for forever, `None` for once.
pub(crate) fn repeats(plays: u32) -> Option<u16> {
    match plays {
        1 => None,
        0 => Some(0),
        n => Some(u16::try_from(n - 1).unwrap_or(u16::MAX)),
    }
}

/// Draws straight-alpha `src` over `dst`, both RGBA8.
// every quotient below is at most 255
#[allow(clippy::cast_possible_truncation)]
fn over(dst: &mut [u8; 4], src: &[u8; 4]) {
    let sa = u32::from(src[3]);
    if sa == 255 {
        *dst = *src;
        return;
    }
    if sa == 0 {
        return;
    }
    let da = u32::from(dst[3]);
    // dst weight once src covers sa/255 of it, scaled by 255
    let dw = da * (255 - sa);
    let out = sa * 255 + dw;
    for i in 0..3 {
        let sum = u32::from(src[i]) * sa * 255 + u32::from(dst[i]) * dw;
        dst[i] = ((sum + out / 2) / out) as u8;
    }
    dst[3] = ((out + 127) / 255) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(x: usize, y: usize, width: usize, height: usize) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn canvas(width: u32, height: u32) -> Canvas {
        Canvas::new(width, height, &Limits::default()).unwrap()
    }

    #[test]
    fn opaque_source_replaces_and_clear_source_keeps() {
        let mut dst = [10, 20, 30, 200];
        over(&mut dst, &[1, 2, 3, 255]);
        assert_eq!(dst, [1, 2, 3, 255]);
        over(&mut dst, &[9, 9, 9, 0]);
        assert_eq!(dst, [1, 2, 3, 255]);
    }

    #[test]
    fn half_alpha_over_opaque_mixes_halfway() {
        let mut dst = [0, 0, 0, 255];
        over(&mut dst, &[255, 255, 255, 128]);
        assert_eq!(dst[3], 255);
        assert!(dst[0].abs_diff(128) <= 1);
    }

    #[test]
    fn source_over_transparent_keeps_the_source() {
        let mut dst = [0, 0, 0, 0];
        over(&mut dst, &[40, 50, 60, 100]);
        assert_eq!(dst, [40, 50, 60, 100]);
    }

    #[test]
    fn rects_outside_the_canvas_are_damaged() {
        let mut canvas = canvas(2, 2);
        let px = [0; 8];
        assert_eq!(
            canvas.draw(rect(1, 0, 2, 1), &px, false, Dispose::Keep),
            Err(Error::Damaged)
        );
        assert_eq!(
            canvas.draw(rect(usize::MAX, 0, 1, 1), &px[..4], false, Dispose::Keep),
            Err(Error::Damaged)
        );
        assert_eq!(
            canvas.draw(rect(0, 0, 2, 1), &px[..4], false, Dispose::Keep),
            Err(Error::Damaged)
        );
    }

    #[test]
    fn background_clears_and_previous_restores() {
        let mut canvas = canvas(2, 1);
        canvas
            .draw(rect(0, 0, 2, 1), &[1; 8], false, Dispose::Keep)
            .unwrap();
        canvas
            .draw(rect(0, 0, 1, 1), &[2; 4], false, Dispose::Previous)
            .unwrap();
        assert_eq!(canvas.pixels, [2, 2, 2, 2, 1, 1, 1, 1]);
        canvas
            .draw(rect(1, 0, 1, 1), &[3; 4], false, Dispose::Background)
            .unwrap();
        // the first pixel is back to what it was before the Previous frame
        assert_eq!(canvas.pixels, [1, 1, 1, 1, 3, 3, 3, 3]);
        canvas
            .draw(rect(0, 0, 1, 1), &[4; 4], false, Dispose::Keep)
            .unwrap();
        assert_eq!(canvas.pixels, [4, 4, 4, 4, 0, 0, 0, 0]);
    }

    #[test]
    fn plays_become_repeats() {
        assert_eq!(repeats(1), None);
        assert_eq!(repeats(0), Some(0));
        assert_eq!(repeats(3), Some(2));
        assert_eq!(repeats(u32::MAX), Some(u16::MAX));
    }

    #[test]
    fn admit_counts_frames_and_bytes() {
        let limits = Limits {
            max_frames: 2,
            max_total_bytes: 100,
            ..Limits::default()
        };
        assert_eq!(admit(&limits, 1, 50), Ok(()));
        assert_eq!(admit(&limits, 1, 51), Err(Error::TooLarge));
        assert_eq!(admit(&limits, 2, 1), Err(Error::TooManyFrames));
    }
}
