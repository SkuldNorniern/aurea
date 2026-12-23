//! GIF: the first frame or every frame, with interlacing, transparency and disposal, drawn on a
//! canvas the size of the logical screen.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::{Error, Frame, Image, Limits, copied};
use alloc::vec::Vec;
use core::mem::take;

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

#[derive(Clone, Copy, Default)]
struct Control {
    delay_ms: u32,
    transparent: Option<u8>,
    disposal: u8,
}

#[derive(Clone, Copy)]
struct Placement {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    interlaced: bool,
}

pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    rgba: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let mut reader = Reader::over(bytes, limits, take(rgba))?;
    reader.draw_next()?.ok_or(Error::Damaged)?;
    *rgba = reader.canvas;
    Ok((reader.size.0 as u32, reader.size.1 as u32))
}

/// Draws the frames of a GIF one after another.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    max_pixels: u64,
    size: (usize, usize),
    global: &'a [u8],
    canvas: Vec<u8>,
    saved: Vec<u8>,
    control: Control,
    /// The frame drawn last and its disposal, done before the next one is drawn.
    shown: Option<(Placement, u8)>,
    pub loop_count: Option<u16>,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        Self::over(bytes, limits, Vec::new())
    }

    /// Draws on `canvas`, reusing its allocation.
    fn over(bytes: &'a [u8], limits: &Limits, mut canvas: Vec<u8>) -> Result<Self, Error> {
        let size = screen(bytes)?;
        let count = limits.rgba_len(size.0 as u32, size.1 as u32)?;
        let flags = *bytes.get(10).ok_or(Error::Damaged)?;
        let mut at = 13;
        let global = palette(bytes, &mut at, flags)?;
        canvas.clear();
        canvas
            .try_reserve_exact(count)
            .map_err(|_| Error::TooLarge)?;
        canvas.resize(count, 0);
        Ok(Self {
            bytes,
            at,
            max_pixels: limits.max_pixels,
            size,
            global,
            canvas,
            saved: Vec::new(),
            control: Control::default(),
            shown: None,
            loop_count: None,
        })
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>, Error> {
        let Some(delay_ms) = self.draw_next()? else {
            return Ok(None);
        };
        let pixels = copied(&self.canvas)?;
        let image = Image::new((self.size.0 as u32, self.size.1 as u32), pixels);
        Ok(Some(Frame { image, delay_ms }))
    }

    /// Draws the next frame on the canvas and gives its delay, or `None` after the last.
    fn draw_next(&mut self) -> Result<Option<u32>, Error> {
        loop {
            match *self.bytes.get(self.at).ok_or(Error::Damaged)? {
                0x21 => self.extension()?,
                0x2C => return self.frame().map(Some),
                0x3B if self.shown.is_some() => return Ok(None),
                _ => return Err(Error::Damaged),
            }
        }
    }

    fn extension(&mut self) -> Result<(), Error> {
        let (bytes, at) = (self.bytes, self.at);
        let label = *bytes.get(at + 1).ok_or(Error::Damaged)?;
        let identity = bytes.get(at + 3..at + 14);
        let netscape = identity == Some(b"NETSCAPE2.0".as_slice())
            || identity == Some(b"ANIMEXTS1.0".as_slice());
        if let Some(&[low, high]) = bytes.get(at + 16..at + 18)
            && label == 0xFF
            && netscape
            && bytes.get(at + 14..at + 16) == Some(&[3, 1][..])
        {
            self.loop_count = Some(u16::from_le_bytes([low, high]));
        }
        if label == 0xF9 && bytes.get(at + 2).copied() == Some(4) {
            let packed = *bytes.get(at + 3).ok_or(Error::Damaged)?;
            self.control = Control {
                delay_ms: le16(bytes, at + 4)? as u32 * 10,
                disposal: (packed >> 2) & 7,
                transparent: if packed & 1 != 0 {
                    Some(*bytes.get(at + 6).ok_or(Error::Damaged)?)
                } else {
                    None
                },
            };
        }
        self.at = skip_blocks(bytes, at + 2)?;
        Ok(())
    }

    fn frame(&mut self) -> Result<u32, Error> {
        let (bytes, at) = (self.bytes, self.at);
        let packed = *bytes.get(at + 9).ok_or(Error::Damaged)?;
        let place = Placement {
            left: le16(bytes, at + 1)?,
            top: le16(bytes, at + 3)?,
            width: le16(bytes, at + 5)?,
            height: le16(bytes, at + 7)?,
            interlaced: packed & 0x40 != 0,
        };
        self.at += 10;
        let local = palette(bytes, &mut self.at, packed)?;
        let colours = if packed & 0x80 != 0 {
            local
        } else {
            self.global
        };
        let min_code = u32::from(*bytes.get(self.at).ok_or(Error::Damaged)?);
        if !(1..=11).contains(&min_code) {
            return Err(Error::Damaged);
        }
        self.at += 1;
        let data = read_blocks(bytes, &mut self.at)?;
        let pixels = place
            .width
            .checked_mul(place.height)
            .ok_or(Error::Damaged)?;
        if pixels as u64 > self.max_pixels {
            return Err(Error::TooLarge);
        }
        let indices = lzw::decode(&data, min_code, pixels)?;
        if let Some((place, disposal)) = self.shown.take() {
            dispose(&mut self.canvas, self.size, place, disposal, &self.saved);
        }
        let control = take(&mut self.control);
        if control.disposal == 3 {
            self.saved.clear();
            self.saved.extend_from_slice(&self.canvas);
        }
        draw(
            &mut self.canvas,
            self.size,
            place,
            &indices,
            colours,
            control.transparent,
        );
        self.shown = Some((place, control.disposal));
        Ok(control.delay_ms)
    }
}

/// The colour table at `at`, moved past it, or an empty one when `flags` has none.
fn palette<'a>(bytes: &'a [u8], at: &mut usize, flags: u8) -> Result<&'a [u8], Error> {
    if flags & 0x80 == 0 {
        return Ok(&[]);
    }
    let end = *at + (3 << ((flags & 7) + 1));
    let table = bytes.get(*at..end).ok_or(Error::Damaged)?;
    *at = end;
    Ok(table)
}

/// The data of the blocks at `at`, joined, moved past them.
fn read_blocks(bytes: &[u8], at: &mut usize) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    loop {
        let size = usize::from(*bytes.get(*at).ok_or(Error::Damaged)?);
        *at += 1;
        if size == 0 {
            return Ok(data);
        }
        data.extend_from_slice(bytes.get(*at..*at + size).ok_or(Error::Damaged)?);
        *at += size;
    }
}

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
    fn gif_without_an_image_is_damaged() {
        let gif = finish(header(1, 1));
        assert_eq!(
            decode_animation(&gif, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }
}
