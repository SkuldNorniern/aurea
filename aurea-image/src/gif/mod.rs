//! GIF: every frame composed onto a transparent canvas of the logical screen size, with local or
//! global colour tables, transparency, interlacing and per-frame delays.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::{Animation, Error, Frame, Image, Limits};
use alloc::vec::Vec;

mod lzw;

const PROGRESSIVE: [(usize, usize); 4] = [(0, 8), (4, 8), (2, 4), (1, 2)];
const SEQUENTIAL: [(usize, usize); 1] = [(0, 1)];

fn le16(bytes: &[u8], at: usize) -> Result<usize, Error> {
    let low = *bytes.get(at).ok_or(Error::Damaged)?;
    let high = *bytes.get(at + 1).ok_or(Error::Damaged)?;
    Ok(usize::from(u16::from_le_bytes([low, high])))
}

fn screen(bytes: &[u8]) -> Result<(usize, usize), Error> {
    Ok((le16(bytes, 6)?, le16(bytes, 8)?))
}

/// What the graphic control extension before a frame says about it.
#[derive(Clone, Copy, Default)]
struct Control {
    delay_ms: u32,
    transparent: Option<u8>,
    disposal: u8,
}

/// Where a frame sits on the canvas and how its rows are stored.
#[derive(Clone, Copy)]
struct Placement {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    interlaced: bool,
}

/// Decodes the first frame of `bytes` into `rgba`.
pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    rgba: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    walk(bytes, limits, rgba, |_, _| Ok(false))?;
    let (width, height) = screen(bytes)?;
    Ok((width as u32, height as u32))
}

/// Decodes every frame of `bytes`, each as a full canvas with its delay.
pub(crate) fn decode_animation(bytes: &[u8], limits: &Limits) -> Result<Animation, Error> {
    let (width, height) = screen(bytes)?;
    let mut canvas = Vec::new();
    let mut frames = Vec::new();
    let loop_count = walk(bytes, limits, &mut canvas, |pixels, delay_ms| {
        if frames.len() == limits.max_frames {
            return Err(Error::TooManyFrames);
        }
        if pixels.len().saturating_mul(frames.len() + 1) > limits.max_total_bytes {
            return Err(Error::TooLarge);
        }
        frames.push(Frame {
            image: Image {
                width: width as u32,
                height: height as u32,
                pixels: pixels.to_vec(),
            },
            delay_ms,
        });
        Ok(true)
    })?;
    Ok(Animation { frames, loop_count })
}

/// Composes frames into `canvas` in order and hands each composed canvas to `on_frame` with its
/// delay, until `on_frame` returns `false` or the trailer is reached.
#[allow(clippy::cognitive_complexity)]
fn walk(
    bytes: &[u8],
    limits: &Limits,
    canvas: &mut Vec<u8>,
    mut on_frame: impl FnMut(&[u8], u32) -> Result<bool, Error>,
) -> Result<Option<u16>, Error> {
    let (width, height) = screen(bytes)?;
    let count = limits.rgba_len(width as u32, height as u32)?;
    let flags = *bytes.get(10).ok_or(Error::Damaged)?;
    let mut at = 13;
    let mut global: &[u8] = &[];
    if flags & 0x80 != 0 {
        let size = 3 << ((flags & 7) + 1);
        global = bytes.get(at..at + size).ok_or(Error::Damaged)?;
        at += size;
    }
    canvas.clear();
    canvas
        .try_reserve_exact(count)
        .map_err(|_| Error::TooLarge)?;
    canvas.resize(count, 0);
    let mut control = Control::default();
    let mut delivered = false;
    let mut saved = Vec::new();
    let mut loop_count = None;
    loop {
        match *bytes.get(at).ok_or(Error::Damaged)? {
            0x21 => {
                let label = *bytes.get(at + 1).ok_or(Error::Damaged)?;
                let identity = bytes.get(at + 3..at + 14);
                let netscape = identity == Some(b"NETSCAPE2.0".as_slice())
                    || identity == Some(b"ANIMEXTS1.0".as_slice());
                if let Some(&[low, high]) = bytes.get(at + 16..at + 18)
                    && label == 0xFF
                    && netscape
                    && bytes.get(at + 14..at + 16) == Some(&[3, 1][..])
                {
                    loop_count = Some(u16::from_le_bytes([low, high]));
                }
                if label == 0xF9 && bytes.get(at + 2).copied() == Some(4) {
                    let packed = *bytes.get(at + 3).ok_or(Error::Damaged)?;
                    control.delay_ms = le16(bytes, at + 4)? as u32 * 10;
                    control.disposal = (packed >> 2) & 7;
                    control.transparent = if packed & 1 != 0 {
                        Some(*bytes.get(at + 6).ok_or(Error::Damaged)?)
                    } else {
                        None
                    };
                }
                at = skip_blocks(bytes, at + 2)?;
            }
            0x2C => {
                let packed = *bytes.get(at + 9).ok_or(Error::Damaged)?;
                let place = Placement {
                    left: le16(bytes, at + 1)?,
                    top: le16(bytes, at + 3)?,
                    width: le16(bytes, at + 5)?,
                    height: le16(bytes, at + 7)?,
                    interlaced: packed & 0x40 != 0,
                };
                at += 10;
                let mut palette = global;
                if packed & 0x80 != 0 {
                    let size = 3 << ((packed & 7) + 1);
                    palette = bytes.get(at..at + size).ok_or(Error::Damaged)?;
                    at += size;
                }
                let min_code = u32::from(*bytes.get(at).ok_or(Error::Damaged)?);
                if !(1..=11).contains(&min_code) {
                    return Err(Error::Damaged);
                }
                at += 1;
                let mut data = Vec::new();
                loop {
                    let size = usize::from(*bytes.get(at).ok_or(Error::Damaged)?);
                    at += 1;
                    if size == 0 {
                        break;
                    }
                    data.extend_from_slice(bytes.get(at..at + size).ok_or(Error::Damaged)?);
                    at += size;
                }
                let pixels = place
                    .width
                    .checked_mul(place.height)
                    .ok_or(Error::Damaged)?;
                if pixels as u64 > limits.max_pixels {
                    return Err(Error::TooLarge);
                }
                let indices = lzw::decode(&data, min_code, pixels)?;
                if control.disposal == 3 {
                    saved.clear();
                    saved.extend_from_slice(canvas);
                }
                draw(
                    canvas,
                    (width, height),
                    place,
                    &indices,
                    palette,
                    control.transparent,
                );
                delivered = true;
                if !on_frame(canvas, control.delay_ms)? {
                    return Ok(loop_count);
                }
                dispose(canvas, (width, height), place, control.disposal, &saved);
                control = Control::default();
            }
            0x3B if delivered => return Ok(loop_count),
            _ => return Err(Error::Damaged),
        }
    }
}

/// Paints one frame's opaque pixels over `canvas`. Transparent indices and indices missing from
/// the colour table leave the canvas as it was.
fn draw(
    canvas: &mut [u8],
    (width, height): (usize, usize),
    place: Placement,
    indices: &[u8],
    palette: &[u8],
    transparent: Option<u8>,
) {
    for (source_row, row) in row_order(place.height, place.interlaced).enumerate() {
        let y = place.top + row;
        if y >= height {
            continue;
        }
        for column in 0..place.width {
            let x = place.left + column;
            if x >= width {
                continue;
            }
            let Some(&index) = indices.get(source_row * place.width + column) else {
                continue;
            };
            if Some(index) == transparent {
                continue;
            }
            let p = usize::from(index) * 3;
            if let Some(colour) = palette.get(p..p + 3) {
                let out = (y * width + x) * 4;
                canvas[out..out + 3].copy_from_slice(colour);
                canvas[out + 3] = 255;
            }
        }
    }
}

/// Applies a frame's disposal method once the frame has been shown. Methods 0 and 1 keep the
/// canvas, 2 clears the frame's area to transparent, 3 restores the canvas from before the frame.
/// Methods 4 to 7 are undefined and keep the canvas.
fn dispose(
    canvas: &mut [u8],
    (width, height): (usize, usize),
    place: Placement,
    method: u8,
    saved: &[u8],
) {
    match method {
        2 => {
            let right = (place.left + place.width).min(width);
            let left = place.left.min(width);
            for row in place.top..(place.top + place.height).min(height) {
                canvas[(row * width + left) * 4..(row * width + right) * 4].fill(0);
            }
        }
        3 => canvas.copy_from_slice(saved),
        _ => {}
    }
}

/// Canvas rows in the order a frame stores them: top to bottom, or in the four interlace passes.
fn row_order(height: usize, interlaced: bool) -> impl Iterator<Item = usize> {
    let passes: &'static [(usize, usize)] = if interlaced {
        &PROGRESSIVE
    } else {
        &SEQUENTIAL
    };
    passes
        .iter()
        .flat_map(move |&(start, step)| (start..height).step_by(step))
}

fn skip_blocks(bytes: &[u8], mut at: usize) -> Result<usize, Error> {
    loop {
        let size = usize::from(*bytes.get(at).ok_or(Error::Damaged)?);
        at += 1 + size;
        if size == 0 {
            return Ok(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_animation;
    use alloc::vec;

    const PALETTE: [u8; 12] = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    /// Packs `(code, width)` pairs least significant bit first, as GIF sub-blocks carry them.
    fn lzw_bytes(codes: &[(u16, u8)]) -> Vec<u8> {
        let (mut out, mut buffer, mut bits) = (Vec::new(), 0u32, 0u32);
        for &(code, width) in codes {
            buffer |= u32::from(code) << bits;
            bits += u32::from(width);
            while bits >= 8 {
                out.push(buffer as u8);
                buffer >>= 8;
                bits -= 8;
            }
        }
        if bits > 0 {
            out.push(buffer as u8);
        }
        out
    }

    /// Two-colour-index LZW stream for `indices` at a minimum code size of two: a clear code, one
    /// code per index, then end. Table growth never reaches the width of the end code.
    fn lzw_literal(indices: &[u8]) -> Vec<u8> {
        let mut codes = vec![(4u16, 3u8)];
        codes.extend(indices.iter().map(|&i| (u16::from(i), 3u8)));
        codes.push((5, 3));
        lzw_bytes(&codes)
    }

    fn header(width: u16, height: u16) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&[0x81, 0, 0]);
        out.extend_from_slice(&PALETTE);
        out
    }

    fn control(delay_cs: u16, disposal: u8, transparent: Option<u8>) -> Vec<u8> {
        let packed = (disposal << 2) | u8::from(transparent.is_some());
        let [lo, hi] = delay_cs.to_le_bytes();
        vec![0x21, 0xF9, 4, packed, lo, hi, transparent.unwrap_or(0), 0]
    }

    /// An image descriptor with `packed` flags; `local` is written only when the flags ask for it.
    fn image(geometry: [u16; 4], packed: u8, local: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x2C];
        for v in geometry {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(packed);
        if packed & 0x80 != 0 {
            out.extend_from_slice(local);
        }
        out.push(2);
        out.push(u8::try_from(data.len()).unwrap_or(u8::MAX));
        out.extend_from_slice(data);
        out.push(0);
        out
    }

    fn finish(mut gif: Vec<u8>) -> Vec<u8> {
        gif.push(0x3B);
        gif
    }

    fn rgba(pixels: &[[u8; 4]]) -> Vec<u8> {
        pixels.concat()
    }

    #[test]
    fn a_transparent_index_leaves_its_pixel_clear() {
        let mut gif = b"GIF89a\x02\x00\x01\x00\x80\x00\x00".to_vec();
        gif.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
        gif.extend_from_slice(&[0x21, 0xF9, 4, 1, 0, 0, 0, 0]);
        gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 1, 0, 0, 2]);
        let packed: u32 = 4 | (1 << 3) | (5 << 9);
        gif.extend_from_slice(&[2, packed as u8, (packed >> 8) as u8, 0, 0x3B]);
        let mut rgba = Vec::new();
        assert_eq!(decode(&gif, &Limits::default(), &mut rgba).unwrap(), (2, 1));
        assert_eq!(rgba, [255, 255, 255, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn two_frame_gif_yields_two_frames_with_delays() {
        let mut gif = header(2, 1);
        gif.extend(control(5, 0, None));
        gif.extend(image([0, 0, 2, 1], 0, &[], &lzw_literal(&[1, 2])));
        gif.extend(control(30, 0, None));
        gif.extend(image([1, 0, 1, 1], 0, &[], &lzw_literal(&[3])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        let delays: Vec<u32> = animation.frames.iter().map(|f| f.delay_ms).collect();
        assert_eq!(delays, [50, 300]);
        assert_eq!(animation.frames[0].image.pixels, rgba(&[RED, GREEN]));
        assert_eq!(animation.frames[1].image.pixels, rgba(&[RED, BLUE]));
    }

    #[test]
    fn first_frame_decode_stops_before_later_frames() {
        let mut gif = header(1, 1);
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[1])));
        gif.extend(control(1, 0, None));
        gif.extend_from_slice(&[0x2C, 0, 0]);
        let mut rgba = Vec::new();
        assert_eq!(decode(&gif, &Limits::default(), &mut rgba).unwrap(), (1, 1));
        assert_eq!(rgba, RED);
        assert_eq!(
            decode_animation(&gif, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn transparent_index_leaves_the_canvas_pixel_unchanged() {
        let mut gif = header(1, 1);
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[1])));
        gif.extend(control(1, 0, Some(2)));
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[2])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.frames[1].image.pixels, RED);
    }

    #[test]
    fn interlaced_frame_rows_are_placed_by_pass() {
        let mut gif = header(1, 3);
        gif.extend(image(
            [0, 0, 1, 3],
            0x40,
            &[],
            &lzw_bytes(&[(4, 3), (1, 3), (2, 3), (3, 3), (5, 4)]),
        ));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.frames[0].image.pixels, rgba(&[RED, BLUE, GREEN]));
    }

    #[test]
    fn local_colour_table_replaces_the_global_one() {
        let yellow = [255, 255, 0, 255];
        let local = [0, 0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 0];
        let mut gif = header(1, 1);
        gif.extend(image([0, 0, 1, 1], 0x81, &local, &lzw_literal(&[1])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.frames[0].image.pixels, yellow);
    }

    #[test]
    fn disposal_to_background_clears_the_previous_frame_area() {
        let mut gif = header(2, 1);
        gif.extend(control(1, 2, None));
        gif.extend(image([0, 0, 2, 1], 0, &[], &lzw_literal(&[1, 1])));
        gif.extend(control(1, 0, None));
        gif.extend(image([1, 0, 1, 1], 0, &[], &lzw_literal(&[3])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.frames[1].image.pixels, rgba(&[CLEAR, BLUE]));
    }

    #[test]
    fn disposal_none_keeps_the_previous_frame_area() {
        let mut gif = header(2, 1);
        gif.extend(control(1, 1, None));
        gif.extend(image([0, 0, 2, 1], 0, &[], &lzw_literal(&[1, 1])));
        gif.extend(control(1, 0, None));
        gif.extend(image([1, 0, 1, 1], 0, &[], &lzw_literal(&[3])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.frames[1].image.pixels, rgba(&[RED, BLUE]));
    }

    #[test]
    fn disposal_to_previous_restores_the_canvas_before_the_frame() {
        let mut gif = header(2, 1);
        gif.extend(control(1, 0, None));
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[1])));
        gif.extend(control(1, 3, None));
        gif.extend(image([0, 0, 2, 1], 0, &[], &lzw_literal(&[2, 2])));
        gif.extend(control(1, 0, None));
        gif.extend(image([1, 0, 1, 1], 0, &[], &lzw_literal(&[3])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.frames[1].image.pixels, rgba(&[GREEN, GREEN]));
        assert_eq!(animation.frames[2].image.pixels, rgba(&[RED, BLUE]));
    }

    #[test]
    fn frame_count_over_limit_is_refused() {
        let mut gif = header(1, 1);
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[1])));
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[2])));
        let gif = finish(gif);
        let at_limit = Limits {
            max_frames: 2,
            ..Limits::default()
        };
        let over = Limits {
            max_frames: 1,
            ..Limits::default()
        };
        assert!(decode_animation(&gif, &at_limit).is_ok());
        assert_eq!(
            decode_animation(&gif, &over).err(),
            Some(Error::TooManyFrames)
        );
    }

    #[test]
    fn total_frame_bytes_over_limit_is_refused() {
        let mut gif = header(2, 1);
        gif.extend(image([0, 0, 2, 1], 0, &[], &lzw_literal(&[1, 1])));
        gif.extend(image([0, 0, 2, 1], 0, &[], &lzw_literal(&[2, 2])));
        let gif = finish(gif);
        let at_limit = Limits {
            max_total_bytes: 16,
            ..Limits::default()
        };
        let over = Limits {
            max_total_bytes: 15,
            ..Limits::default()
        };
        assert!(decode_animation(&gif, &at_limit).is_ok());
        assert_eq!(decode_animation(&gif, &over).err(), Some(Error::TooLarge));
    }

    #[test]
    fn netscape_block_sets_the_loop_count() {
        let mut gif = header(1, 1);
        gif.extend_from_slice(&[0x21, 0xFF, 11]);
        gif.extend_from_slice(b"NETSCAPE2.0");
        gif.extend_from_slice(&[3, 1, 3, 0, 0]);
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[1])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.loop_count, Some(3));
    }

    #[test]
    fn a_gif_without_a_netscape_block_has_no_loop_count() {
        let mut gif = header(1, 1);
        gif.extend(image([0, 0, 1, 1], 0, &[], &lzw_literal(&[1])));
        let animation = decode_animation(&finish(gif), &Limits::default()).unwrap();
        assert_eq!(animation.loop_count, None);
    }

    #[test]
    fn gif_without_an_image_is_damaged() {
        let gif = finish(header(1, 1));
        assert_eq!(
            decode_animation(&gif, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }
}
