//! VP8L: WebP's lossless bitstream. An image is a few transforms, then an entropy-coded picture
//! (prefix codes, a colour cache, backward references) that the transforms undo, in reverse order.

use crate::webp::wrap::Low;
use alloc::vec::Vec;

use super::bits::BitReader;
use super::huffman::{Code, read_code};
use crate::{Error, filled};

/// A prefix code for each of the five symbol streams of one entropy group.
struct Group {
    green: Code,
    red: Code,
    blue: Code,
    alpha: Code,
    distance: Code,
}

/// A transform as the bitstream gave it, with the widths it works on.
enum Transform {
    Predictor {
        bits: u32,
        data: Vec<u32>,
        width: usize,
    },
    CrossColor {
        bits: u32,
        data: Vec<u32>,
        width: usize,
    },
    SubtractGreen,
    ColorIndexing {
        palette: Vec<u32>,
        width_bits: u32,
        /// The width of the packed indices this transform reads.
        coded_width: usize,
        /// The width of the picture it restores.
        width: usize,
    },
}

/// Decodes a VP8L payload (starting at its signature byte) whose size the container gave as
/// `width` by `height`, into straight RGBA8 in `pixels`.
pub(crate) fn decode(
    data: &[u8],
    width: u32,
    height: u32,
    pixels: &mut Vec<u8>,
) -> Result<(), Error> {
    let mut reader = BitReader::new(data.get(1..).ok_or(Error::Damaged)?);
    let header_width = reader.bits(14)? + 1;
    let header_height = reader.bits(14)? + 1;
    let _alpha_is_used = reader.bit()?;
    if header_width != width || header_height != height || reader.bits(3)? != 0 {
        return Err(Error::Damaged);
    }
    let argb = decode_argb(&mut reader, width as usize, height as usize)?;
    pixels.clear();
    pixels
        .try_reserve_exact(argb.len() * 4)
        .map_err(|_| Error::TooLarge)?;
    for px in &argb {
        pixels.extend_from_slice(&[
            (px >> 16).low_u8(),
            (px >> 8).low_u8(),
            px.low_u8(),
            (px >> 24) as u8,
        ]);
    }
    Ok(())
}

/// The green channel of a bare VP8L image of `width` by `height` (no signature or header), as
/// WebP's alpha chunk stores it.
pub(crate) fn decode_green(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, Error> {
    let mut reader = BitReader::new(data);
    let argb = decode_argb(&mut reader, width, height)?;
    let mut green = Vec::new();
    green
        .try_reserve_exact(argb.len())
        .map_err(|_| Error::TooLarge)?;
    green.extend(argb.iter().map(|px| (px >> 8).low_u8()));
    Ok(green)
}

/// The ARGB pixels of an image of `width` by `height` after the transforms its stream names.
fn decode_argb(reader: &mut BitReader<'_>, width: usize, height: usize) -> Result<Vec<u32>, Error> {
    let mut transforms: Vec<Transform> = Vec::new();
    let mut seen = [false; 4];
    let mut xsize = width;
    while reader.bit()? == 1 {
        let kind = reader.bits(2)? as usize;
        if seen[kind] {
            return Err(Error::Damaged);
        }
        seen[kind] = true;
        transforms.push(match kind {
            0 | 1 => {
                let bits = reader.bits(3)? + 2;
                let data = decode_entropy(
                    reader,
                    subsample(xsize, bits),
                    subsample(height, bits),
                    true,
                )?;
                if kind == 0 {
                    Transform::Predictor {
                        bits,
                        data,
                        width: xsize,
                    }
                } else {
                    Transform::CrossColor {
                        bits,
                        data,
                        width: xsize,
                    }
                }
            }
            2 => Transform::SubtractGreen,
            _ => {
                let colors = reader.bits(8)? as usize + 1;
                let mut palette = decode_entropy(reader, colors, 1, true)?;
                for i in 1..palette.len() {
                    palette[i] = add_argb(palette[i], palette[i - 1]);
                }
                let width_bits = match colors {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                let coded_width = subsample(xsize, width_bits);
                let out_width = xsize;
                xsize = coded_width;
                Transform::ColorIndexing {
                    palette,
                    width_bits,
                    coded_width,
                    width: out_width,
                }
            }
        });
    }

    let mut argb = decode_entropy(reader, xsize, height, false)?;
    for transform in transforms.iter().rev() {
        argb = match transform {
            Transform::Predictor { bits, data, width } => {
                unpredict(&mut argb, *width, height, *bits, data);
                argb
            }
            Transform::CrossColor { bits, data, width } => {
                uncross_colors(&mut argb, *width, height, *bits, data);
                argb
            }
            Transform::SubtractGreen => {
                for px in argb.iter_mut() {
                    let green = (*px >> 8) & 0xFF;
                    let red = ((*px >> 16) + green) & 0xFF;
                    let blue = ((*px & 0xFF) + green) & 0xFF;
                    *px = (*px & 0xFF00_FF00) | (red << 16) | blue;
                }
                argb
            }
            Transform::ColorIndexing {
                palette,
                width_bits,
                coded_width,
                width,
            } => expand_indices(&argb, *coded_width, *width, height, *width_bits, palette)?,
        };
    }

    Ok(argb)
}

/// `size` divided into blocks of `1 << bits`, rounded up.
fn subsample(size: usize, bits: u32) -> usize {
    (size + (1 << bits) - 1) >> bits
}

/// An entropy-coded picture of `width` by `height` pixels, ARGB. Only the main picture has
/// entropy groups from a meta image; sub-pictures share one group.
#[allow(clippy::cognitive_complexity)]
fn decode_entropy(
    reader: &mut BitReader<'_>,
    width: usize,
    height: usize,
    is_sub: bool,
) -> Result<Vec<u32>, Error> {
    let cache_bits = if reader.bit()? == 1 {
        let bits = reader.bits(4)?;
        if !(1..=11).contains(&bits) {
            return Err(Error::Damaged);
        }
        bits
    } else {
        0
    };
    let cache_size = if cache_bits > 0 {
        1usize << cache_bits
    } else {
        0
    };

    let (meta_bits, meta_width, meta) = if !is_sub && reader.bit()? == 1 {
        let bits = reader.bits(3)? + 2;
        let meta_width = subsample(width, bits);
        let image = decode_entropy(reader, meta_width, subsample(height, bits), true)?;
        (bits, meta_width, Some(image))
    } else {
        (0, 0, None)
    };
    let groups = match &meta {
        Some(image) => image
            .iter()
            .map(|px| ((px >> 8) & 0xFFFF) as usize + 1)
            .max()
            .unwrap_or(1),
        None => 1,
    };

    let mut codes = Vec::new();
    codes
        .try_reserve_exact(groups)
        .map_err(|_| Error::TooLarge)?;
    for _ in 0..groups {
        codes.push(Group {
            green: read_code(reader, 256 + 24 + cache_size)?,
            red: read_code(reader, 256)?,
            blue: read_code(reader, 256)?,
            alpha: read_code(reader, 256)?,
            distance: read_code(reader, 40)?,
        });
    }

    let total = width.checked_mul(height).ok_or(Error::TooLarge)?;
    let mut out = filled(total, 0u32)?;
    let mut cache = filled(cache_size, 0u32)?;
    let mut i = 0;
    let mut group = codes.first().ok_or(Error::Damaged)?;
    // where the group was looked up last ends
    let mut until = 0;
    while i < total {
        if let Some(image) = meta.as_ref().filter(|_| i >= until) {
            let (x, y) = (i % width, i / width);
            let index = (image[(y >> meta_bits) * meta_width + (x >> meta_bits)] >> 8) & 0xFFFF;
            group = codes.get(index as usize).ok_or(Error::Damaged)?;
            let end = ((x >> meta_bits) + 1) << meta_bits;
            until = i - x + end.min(width);
        }
        let symbol = usize::from(group.green.read(reader)?);
        if symbol < 256 {
            let red = u32::from(group.red.read(reader)?);
            let blue = u32::from(group.blue.read(reader)?);
            let alpha = u32::from(group.alpha.read(reader)?);
            let px = (alpha << 24) | (red << 16) | (symbol.low_u32() << 8) | blue;
            out[i] = px;
            if cache_bits > 0 {
                cache[cache_index(px, cache_bits)] = px;
            }
            i += 1;
        } else if symbol < 280 {
            let length = prefix_value(reader, symbol - 256)?;
            let distance_symbol = usize::from(group.distance.read(reader)?);
            let distance = plane_distance(prefix_value(reader, distance_symbol)?, width)?;
            if distance > i || i + length > total {
                return Err(Error::Damaged);
            }
            for k in 0..length {
                let px = out[i + k - distance];
                out[i + k] = px;
                if cache_bits > 0 {
                    cache[cache_index(px, cache_bits)] = px;
                }
            }
            i += length;
        } else {
            let px = *cache.get(symbol - 280).ok_or(Error::Damaged)?;
            out[i] = px;
            if cache_bits > 0 {
                cache[cache_index(px, cache_bits)] = px;
            }
            i += 1;
        }
    }
    Ok(out)
}

fn cache_index(px: u32, bits: u32) -> usize {
    (px.wrapping_mul(0x1E35_A7BD) >> (32 - bits)) as usize
}

/// A length or distance from its prefix symbol and the extra bits it names.
fn prefix_value(reader: &mut BitReader<'_>, symbol: usize) -> Result<usize, Error> {
    if symbol < 4 {
        return Ok(symbol + 1);
    }
    let extra = (symbol - 2) >> 1;
    let offset = (2 + (symbol & 1)) << extra;
    Ok(offset + reader.bits(extra.low_u32())? as usize + 1)
}

/// The distance a distance code names. The first 120 codes are a short list of nearby
/// (x, y) offsets from the row above; larger codes are plain distances.
fn plane_distance(code: usize, width: usize) -> Result<usize, Error> {
    if code > 120 {
        return Ok(code - 120);
    }
    let packed = PLANE_CODES[code - 1];
    let y = i64::from(packed >> 4);
    let x = 8 - i64::from(packed & 0xF);
    let distance = y * width as i64 + x;
    usize::try_from(distance.max(1)).map_err(|_| Error::Damaged)
}

/// Each packed entry is a row offset in its high nibble and a column offset, 8 minus the low
/// nibble, in its low nibble.
const PLANE_CODES: [u8; 120] = [
    0x18, 0x07, 0x17, 0x19, 0x28, 0x06, 0x27, 0x29, 0x16, 0x1a, 0x26, 0x2a, 0x38, 0x05, 0x37, 0x39,
    0x15, 0x1b, 0x36, 0x3a, 0x25, 0x2b, 0x48, 0x04, 0x47, 0x49, 0x14, 0x1c, 0x35, 0x3b, 0x46, 0x4a,
    0x24, 0x2c, 0x58, 0x45, 0x4b, 0x34, 0x3c, 0x03, 0x57, 0x59, 0x13, 0x1d, 0x56, 0x5a, 0x23, 0x2d,
    0x44, 0x4c, 0x55, 0x5b, 0x33, 0x3d, 0x68, 0x02, 0x67, 0x69, 0x12, 0x1e, 0x66, 0x6a, 0x22, 0x2e,
    0x54, 0x5c, 0x43, 0x4d, 0x65, 0x6b, 0x32, 0x3e, 0x78, 0x01, 0x77, 0x79, 0x53, 0x5d, 0x11, 0x1f,
    0x64, 0x6c, 0x42, 0x4e, 0x76, 0x7a, 0x21, 0x2f, 0x75, 0x7b, 0x31, 0x3f, 0x63, 0x6d, 0x52, 0x5e,
    0x00, 0x74, 0x7c, 0x41, 0x4f, 0x10, 0x20, 0x62, 0x6e, 0x30, 0x73, 0x7d, 0x51, 0x5f, 0x40, 0x72,
    0x7e, 0x61, 0x6f, 0x50, 0x71, 0x7f, 0x60, 0x70,
];

/// Channel-wise addition of two ARGB pixels, modulo 256 per channel.
fn add_argb(a: u32, b: u32) -> u32 {
    let alpha_green = (a & 0xFF00_FF00).wrapping_add(b & 0xFF00_FF00) & 0xFF00_FF00;
    let red_blue = (a & 0x00FF_00FF).wrapping_add(b & 0x00FF_00FF) & 0x00FF_00FF;
    alpha_green | red_blue
}

/// Channel-wise floor average of two ARGB pixels.
fn average2(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xFEFE_FEFE) >> 1) + (a & b)
}

fn channel(px: u32, shift: u32) -> i32 {
    ((px >> shift) & 0xFF) as i32
}

fn pack(channels: [i32; 4]) -> u32 {
    let mut px = 0u32;
    for (i, value) in channels.iter().enumerate() {
        px |= u32::from(value.low_u8()) << (24 - 8 * i.low_u32());
    }
    px
}

/// The predicted pixel for a predictor mode, from its neighbours.
fn predict(mode: u32, left: u32, top: u32, top_right: u32, top_left: u32) -> u32 {
    match mode {
        1 => left,
        2 => top,
        3 => top_right,
        4 => top_left,
        5 => average2(average2(left, top_right), top),
        6 => average2(left, top_left),
        7 => average2(left, top),
        8 => average2(top_left, top),
        9 => average2(top, top_right),
        10 => average2(average2(left, top_left), average2(top, top_right)),
        11 => {
            // Whichever of left and top is closer to the gradient left + top - top_left.
            let (mut to_top, mut to_left) = (0, 0);
            for shift in [0, 8, 16, 24] {
                let (l, t, tl) = (
                    channel(left, shift),
                    channel(top, shift),
                    channel(top_left, shift),
                );
                to_top += (t - tl).abs();
                to_left += (l - tl).abs();
            }
            if to_top < to_left { left } else { top }
        }
        12 => {
            let mut out = [0i32; 4];
            for (i, shift) in [24, 16, 8, 0].into_iter().enumerate() {
                out[i] = (channel(left, shift) + channel(top, shift) - channel(top_left, shift))
                    .clamp(0, 255);
            }
            pack(out)
        }
        13 => {
            let average = average2(left, top);
            let mut out = [0i32; 4];
            for (i, shift) in [24, 16, 8, 0].into_iter().enumerate() {
                let a = channel(average, shift);
                let b = channel(top_left, shift);
                out[i] = (a + (a - b) / 2).clamp(0, 255);
            }
            pack(out)
        }
        // Mode 0 and the unused modes 14 and 15 predict opaque black.
        _ => 0xFF00_0000,
    }
}

/// Undoes the predictor transform in place: each pixel holds its residual from its prediction.
fn unpredict(pixels: &mut [u32], width: usize, height: usize, bits: u32, data: &[u32]) {
    let blocks = subsample(width, bits);
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let prediction = if y == 0 {
                if x == 0 { 0xFF00_0000 } else { pixels[i - 1] }
            } else if x == 0 {
                pixels[i - width]
            } else {
                let mode = (data[(y >> bits) * blocks + (x >> bits)] >> 8) & 0xF;
                // On the right edge, the top-right pixel is the first pixel of the current row.
                predict(
                    mode,
                    pixels[i - 1],
                    pixels[i - width],
                    pixels[i - width + 1],
                    pixels[i - width - 1],
                )
            };
            pixels[i] = add_argb(pixels[i], prediction);
        }
    }
}

/// Undoes the cross-colour transform in place. Each block's element holds the coefficients for
/// predicting red from green, and blue from green and red.
fn uncross_colors(pixels: &mut [u32], width: usize, height: usize, bits: u32, data: &[u32]) {
    let blocks = subsample(width, bits);
    for y in 0..height {
        for x in 0..width {
            let element = data[(y >> bits) * blocks + (x >> bits)];
            let green_to_red = i32::from(element.low_i8());
            let green_to_blue = i32::from((element >> 8).low_i8());
            let red_to_blue = i32::from((element >> 16).low_i8());
            let i = y * width + x;
            let px = pixels[i];
            let green = i32::from((px >> 8).low_i8());
            let red = (px >> 16) & 0xFF;
            let blue = px & 0xFF;
            let new_red =
                (red.cast_signed() + ((green_to_red * green) >> 5)).cast_unsigned() & 0xFF;
            let new_red_signed = i32::from(new_red.low_i8());
            let new_blue = (blue.cast_signed()
                + ((green_to_blue * green) >> 5)
                + ((red_to_blue * new_red_signed) >> 5))
                .cast_unsigned()
                & 0xFF;
            pixels[i] = (px & 0xFF00_FF00) | (new_red << 16) | new_blue;
        }
    }
}

/// Expands packed palette indices back into colours. `coded_width` is the packed picture's width,
/// `width` the restored one; indices past the palette are transparent black.
fn expand_indices(
    packed: &[u32],
    coded_width: usize,
    width: usize,
    height: usize,
    width_bits: u32,
    palette: &[u32],
) -> Result<Vec<u32>, Error> {
    let per_pixel_bits = 8 >> width_bits;
    let mask = (1u32 << per_pixel_bits) - 1;
    let within = (1usize << width_bits) - 1;
    let mut out = filled(width * height, 0u32)?;
    for y in 0..height {
        for x in 0..width {
            let index_word = packed[y * coded_width + (x >> width_bits)];
            let shift = per_pixel_bits * (x & within).low_u32();
            let index = (((index_word >> 8) & 0xFF) >> shift) & mask;
            out[y * width + x] = palette.get(index as usize).copied().unwrap_or(0);
        }
    }
    Ok(out)
}
