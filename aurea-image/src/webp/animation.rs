//! Animated WebP: the VP8X canvas size, the ANIM loop count and the ANMF frames, each frame a
//! VP8 or VP8L image drawn on the canvas. The background colour in ANIM is a hint a viewer may
//! ignore, and is: the canvas starts and clears to transparent black, as GIF does here.

use super::{chunks, decode_still, image_in, le16, riff_body};
use crate::anim::{Canvas, Dispose, Rect, admit, repeats};
use crate::{Animation, Error, Frame, Image, Limits};
use alloc::vec::Vec;

/// A 24-bit little-endian value.
fn le24(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let b = bytes.get(at..at + 3).ok_or(Error::Damaged)?;
    Ok(u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16)
}

/// The frames of an animated file, or only the first with `first_only`.
pub(crate) fn decode(bytes: &[u8], limits: &Limits, first_only: bool) -> Result<Animation, Error> {
    let mut canvas = None;
    let mut size = None;
    let mut plays = None;
    let mut frames = Vec::new();
    let mut pixels = Vec::new();
    for chunk in chunks(riff_body(bytes)?) {
        match chunk? {
            (b"VP8X", _) if size.is_some() => return Err(Error::Damaged),
            (b"VP8X", data) => {
                size = Some((le24(data, 4)? + 1, le24(data, 7)? + 1));
            }
            (b"ANIM", data) => plays = Some(u32::from(le16(data, 4).ok_or(Error::Damaged)?)),
            (b"ANMF", data) => {
                let (width, height) = size.ok_or(Error::Damaged)?;
                if canvas.is_none() {
                    canvas = Some(Canvas::new(width, height, limits)?);
                }
                let canvas = canvas.as_mut().ok_or(Error::Damaged)?;
                admit(limits, frames.len(), canvas.len())?;
                frames.push(frame(data, canvas, limits, &mut pixels, (width, height))?);
                if first_only {
                    break;
                }
            }
            _ => {}
        }
    }
    if frames.is_empty() {
        return Err(Error::Damaged);
    }
    Ok(Animation {
        frames,
        loop_count: plays.and_then(repeats),
    })
}

/// Draws one ANMF payload on `canvas` and returns the canvas as that frame.
fn frame(
    data: &[u8],
    canvas: &mut Canvas,
    limits: &Limits,
    pixels: &mut Vec<u8>,
    (width, height): (u32, u32),
) -> Result<Frame, Error> {
    let rect = Rect {
        x: 2 * le24(data, 0)? as usize,
        y: 2 * le24(data, 3)? as usize,
        width: le24(data, 6)? as usize + 1,
        height: le24(data, 9)? as usize + 1,
    };
    let delay_ms = le24(data, 12)?;
    let flags = *data.get(15).ok_or(Error::Damaged)?;
    let still = image_in(&data[16..])?.ok_or(Error::Damaged)?;
    if still.width as usize != rect.width || still.height as usize != rect.height {
        return Err(Error::Damaged);
    }
    decode_still(&still, limits, pixels)?;
    let dispose = if flags & 1 != 0 {
        Dispose::Background
    } else {
        Dispose::Keep
    };
    canvas.draw(rect, pixels, flags & 2 == 0, dispose)?;
    Ok(Frame {
        image: Image {
            width,
            height,
            pixels: canvas.snapshot()?,
        },
        delay_ms,
    })
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)]
mod tests {
    use super::super::decode_animation;
    use super::*;
    use crate::decode;
    use alloc::vec;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0; 4];

    /// A VP8L payload of one colour: no transforms, five one-symbol prefix codes.
    fn solid(width: u32, height: u32, [r, g, b, a]: [u8; 4]) -> Vec<u8> {
        let mut bits = 0u128;
        let mut at = 0;
        let mut put = |value: u128, count: u32| {
            bits |= value << at;
            at += count;
        };
        put(u128::from(width - 1), 14);
        put(u128::from(height - 1), 14);
        put(1, 1);
        put(0, 3);
        // no transform, no colour cache, no meta codes
        put(0, 3);
        // green, red, blue, alpha, distance: a simple code of one 8-bit symbol
        for symbol in [g, r, b, a, 0] {
            put(1, 1);
            put(0, 1);
            put(1, 1);
            put(u128::from(symbol), 8);
        }
        let mut data = vec![0x2F];
        data.extend_from_slice(&bits.to_le_bytes()[..at.div_ceil(8) as usize]);
        data
    }

    fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn le24(v: u32) -> [u8; 3] {
        [v as u8, (v >> 8) as u8, (v >> 16) as u8]
    }

    /// An ANMF chunk of a `w` by `h` solid frame at pixel offset (`x`, `y`), which must be even.
    #[allow(clippy::too_many_arguments)]
    fn anmf(x: u32, y: u32, w: u32, h: u32, delay: u32, flags: u8, colour: [u8; 4]) -> Vec<u8> {
        let mut body = Vec::new();
        for v in [x / 2, y / 2, w - 1, h - 1, delay] {
            body.extend_from_slice(&le24(v));
        }
        body.push(flags);
        body.extend_from_slice(&chunk(b"VP8L", &solid(w, h, colour)));
        chunk(b"ANMF", &body)
    }

    fn file(width: u32, height: u32, plays: Option<u16>, frames: &[Vec<u8>]) -> Vec<u8> {
        let mut vp8x = vec![0x12, 0, 0, 0];
        vp8x.extend_from_slice(&le24(width - 1));
        vp8x.extend_from_slice(&le24(height - 1));
        let mut body = b"WEBP".to_vec();
        body.extend_from_slice(&chunk(b"VP8X", &vp8x));
        if let Some(plays) = plays {
            let mut anim = vec![0; 4];
            anim.extend_from_slice(&plays.to_le_bytes());
            body.extend_from_slice(&chunk(b"ANIM", &anim));
        }
        for frame in frames {
            body.extend_from_slice(frame);
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn pixel(frame: &Frame, x: usize) -> [u8; 4] {
        frame.image.pixels[x * 4..x * 4 + 4].try_into().unwrap()
    }

    // no flag bits: blend over, keep. bit 0: dispose to background. bit 1: no blend.

    #[test]
    fn frames_are_full_canvases_with_delays_and_loops() {
        let bytes = file(
            4,
            1,
            Some(5),
            &[anmf(0, 0, 2, 1, 40, 0, RED), anmf(2, 0, 2, 1, 70, 0, BLUE)],
        );
        let animation = decode_animation(&bytes, &Limits::default()).unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.loop_count, Some(4));
        assert_eq!(
            animation
                .frames
                .iter()
                .map(|f| f.delay_ms)
                .collect::<Vec<_>>(),
            [40, 70]
        );
        let last = &animation.frames[1];
        assert_eq!((last.image.width, last.image.height), (4, 1));
        assert_eq!(pixel(last, 0), RED);
        assert_eq!(pixel(last, 3), BLUE);
        assert_eq!(pixel(&animation.frames[0], 3), CLEAR);
    }

    #[test]
    fn missing_or_zero_anim_loops_once_or_forever() {
        let frames = [anmf(0, 0, 2, 1, 10, 0, RED)];
        let limits = Limits::default();
        let once = decode_animation(&file(2, 1, None, &frames), &limits).unwrap();
        assert_eq!(once.loop_count, None);
        let forever = decode_animation(&file(2, 1, Some(0), &frames), &limits).unwrap();
        assert_eq!(forever.loop_count, Some(0));
    }

    #[test]
    fn decode_gives_the_first_composed_frame() {
        let bytes = file(
            4,
            1,
            None,
            &[anmf(2, 0, 2, 1, 40, 0, RED), anmf(0, 0, 2, 1, 70, 0, BLUE)],
        );
        let image = decode(&bytes, &Limits::default()).unwrap();
        assert_eq!((image.width, image.height), (4, 1));
        assert_eq!(&image.pixels[..4], CLEAR);
        assert_eq!(&image.pixels[8..12], RED);
    }

    #[test]
    fn dispose_to_background_clears_the_frame_area() {
        let bytes = file(
            2,
            1,
            None,
            &[anmf(0, 0, 2, 1, 10, 1, RED), anmf(0, 0, 2, 1, 10, 0, CLEAR)],
        );
        let animation = decode_animation(&bytes, &Limits::default()).unwrap();
        assert_eq!(pixel(&animation.frames[0], 0), RED);
        assert_eq!(pixel(&animation.frames[1], 0), CLEAR);
    }

    #[test]
    fn blend_over_keeps_what_a_clear_frame_does_not_cover() {
        let bytes = file(
            2,
            1,
            None,
            &[anmf(0, 0, 2, 1, 10, 0, RED), anmf(0, 0, 2, 1, 10, 0, CLEAR)],
        );
        let animation = decode_animation(&bytes, &Limits::default()).unwrap();
        assert_eq!(pixel(&animation.frames[1], 0), RED);
    }

    #[test]
    fn no_blend_replaces_with_the_frame() {
        let bytes = file(
            2,
            1,
            None,
            &[anmf(0, 0, 2, 1, 10, 0, RED), anmf(0, 0, 2, 1, 10, 2, CLEAR)],
        );
        let animation = decode_animation(&bytes, &Limits::default()).unwrap();
        assert_eq!(pixel(&animation.frames[1], 0), CLEAR);
    }

    #[test]
    fn a_second_header_is_damaged() {
        let second = chunk(b"VP8X", &[0x12, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
        let bytes = file(
            4,
            1,
            None,
            &[
                anmf(0, 0, 2, 1, 40, 0, RED),
                second,
                anmf(2, 0, 2, 1, 70, 0, BLUE),
            ],
        );
        assert_eq!(
            decode_animation(&bytes, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn frame_outside_the_canvas_is_damaged() {
        let bytes = file(2, 1, None, &[anmf(2, 0, 2, 1, 10, 0, RED)]);
        assert_eq!(
            decode_animation(&bytes, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn frame_whose_image_differs_from_its_header_is_damaged() {
        let mut frame = anmf(0, 0, 2, 1, 10, 0, RED);
        // the frame header says 3 wide
        frame[8 + 6] = 2;
        let bytes = file(4, 1, None, &[frame]);
        assert_eq!(
            decode_animation(&bytes, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn animation_without_frames_is_damaged() {
        let bytes = file(2, 1, None, &[]);
        assert_eq!(
            decode(&bytes, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn frame_count_and_total_bytes_are_capped() {
        let frames = [anmf(0, 0, 2, 1, 10, 0, RED), anmf(0, 0, 2, 1, 10, 0, BLUE)];
        let bytes = file(2, 1, None, &frames);
        let few = Limits {
            max_frames: 1,
            ..Limits::default()
        };
        assert_eq!(
            decode_animation(&bytes, &few).err(),
            Some(Error::TooManyFrames)
        );
        let small = Limits {
            max_total_bytes: 8,
            ..Limits::default()
        };
        assert_eq!(
            decode_animation(&bytes, &small).err(),
            Some(Error::TooLarge)
        );
        // the first frame alone fits the byte cap
        assert!(decode(&bytes, &small).is_ok());
    }

    #[test]
    fn still_file_is_one_frame() {
        let mut body = b"WEBP".to_vec();
        body.extend_from_slice(&chunk(b"VP8L", &solid(1, 1, RED)));
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&body);
        let animation = decode_animation(&bytes, &Limits::default()).unwrap();
        assert_eq!(animation.frames.len(), 1);
        assert_eq!(pixel(&animation.frames[0], 0), RED);
    }
}
