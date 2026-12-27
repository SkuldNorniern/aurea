//! VP8L: WebP's lossless bitstream. An image is a few transforms, then an entropy-coded picture
//! (prefix codes, a colour cache, backward references) that the transforms undo, in reverse order.

use crate::webp::wrap::Low;
use alloc::vec::Vec;

use super::bits::{BitReader, PEEKED};
use super::huffman::{Code, Peeked, read_code};
use super::transform::{Blocks, Coded, Palette, Transform, add_argb};
use crate::{Error, filled};

/// A prefix code for each of the five symbol streams of one entropy group.
struct Group {
    green: Code,
    red: Code,
    blue: Code,
    alpha: Code,
    distance: Code,
    /// The colour without its green, when only that is coded.
    rest: Option<u32>,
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
    let (width, height) = (width as usize, height as usize);
    let coded = read_coded(&mut reader, width, height)?;
    let len = width * height * 4;
    pixels.truncate(len);
    pixels
        .try_reserve_exact(len - pixels.len())
        .map_err(|_| Error::TooLarge)?;
    pixels.resize(len, 0);
    let (out, _) = pixels.as_chunks_mut();
    // the alpha goes from the first byte to the last
    coded.undo(out, |px| px.rotate_left(8).to_be_bytes())
}

/// The green channel of a bare VP8L image of `width` by `height` (no signature or header), as
/// WebP's alpha chunk stores it.
pub(crate) fn decode_green(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, Error> {
    let coded = read_coded(&mut BitReader::new(data), width, height)?;
    let mut green = filled(width * height, 0)?;
    let (out, _) = green.as_chunks_mut();
    coded.undo(out, |px| [(px >> 8).low_u8()])?;
    Ok(green)
}

/// Reads an image of `width` by `height` and the transforms its stream names.
fn read_coded(reader: &mut BitReader<'_>, width: usize, height: usize) -> Result<Coded, Error> {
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
                let (columns, rows) = (subsample(xsize, bits), subsample(height, bits));
                let data = decode_entropy(reader, columns, rows, true)?;
                let blocks = Blocks {
                    bits,
                    columns,
                    data,
                };
                if kind == 0 {
                    Transform::Predictor {
                        blocks,
                        above: filled(xsize + 1, 0)?,
                    }
                } else {
                    Transform::CrossColor(blocks)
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
                let width = xsize;
                xsize = subsample(xsize, width_bits);
                Transform::ColorIndexing(Palette {
                    colors: palette,
                    width_bits,
                    width,
                })
            }
        });
    }

    Ok(Coded {
        pixels: decode_entropy(reader, xsize, height, false)?,
        width: xsize,
        transforms,
    })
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
        codes.push(Group::read(reader, cache_size)?);
    }

    let total = width.checked_mul(height).ok_or(Error::TooLarge)?;
    let mut out = filled(total, 0u32)?;
    let mut cache = Cache {
        colors: filled(cache_size, 0u32)?,
        bits: cache_bits,
        end: 0,
    };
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
        let mut peeked = reader.peeked();
        let symbol = usize::from(group.green.next(&mut peeked));
        if symbol < 256 {
            out[i] = group.color(reader, peeked, symbol)?;
            i += 1;
            continue;
        }
        reader.take(&peeked)?;
        if symbol < 280 {
            let length = prefix_value(reader, symbol - 256)?;
            let distance_symbol = usize::from(group.distance.read(reader)?);
            let distance = plane_distance(prefix_value(reader, distance_symbol)?, width)?;
            if distance > i || i + length > total {
                return Err(Error::Damaged);
            }
            repeat(&mut out[i - distance..i + length], distance);
            i += length;
        } else {
            cache.add(&out[..i]);
            out[i] = *cache.colors.get(symbol - 280).ok_or(Error::Damaged)?;
            i += 1;
        }
    }
    Ok(out)
}

impl Group {
    fn read(reader: &mut BitReader<'_>, cache_size: usize) -> Result<Self, Error> {
        let mut group = Self {
            green: read_code(reader, 256 + 24 + cache_size)?,
            red: read_code(reader, 256)?,
            blue: read_code(reader, 256)?,
            alpha: read_code(reader, 256)?,
            distance: read_code(reader, 40)?,
            rest: None,
        };
        let rest = [&group.alpha, &group.red, &group.blue].map(Code::only);
        if let [Some(alpha), Some(red), Some(blue)] = rest {
            group.rest = Some(color([alpha, red, 0, blue]));
        }
        Ok(group)
    }

    /// The colour whose green is `green`, the rest of which follows what was `peeked`.
    #[inline(always)]
    fn color(
        &self,
        reader: &mut BitReader<'_>,
        mut peeked: Peeked,
        green: usize,
    ) -> Result<u32, Error> {
        let green = green.low_u16();
        if let Some(rest) = self.rest {
            reader.take(&peeked)?;
            return Ok(rest | u32::from(green) << 8);
        }
        let red = self.red.next(&mut peeked);
        let blue = self.blue.next(&mut peeked);
        // three codes of 15 bits leave too few for a fourth
        if peeked.used > PEEKED - 15 {
            reader.take(&peeked)?;
            peeked = reader.peeked();
        }
        let alpha = self.alpha.next(&mut peeked);
        reader.take(&peeked)?;
        Ok(color([alpha, red, green, blue]))
    }
}

/// A pixel from its alpha, red, green and blue.
#[inline(always)]
fn color(channels: [u16; 4]) -> u32 {
    channels
        .into_iter()
        .fold(0, |px, channel| px << 8 | u32::from(channel))
}

/// The colours seen lately, by a hash of them.
struct Cache {
    colors: Vec<u32>,
    bits: u32,
    /// How many pixels it has seen.
    end: usize,
}

impl Cache {
    /// Takes in what is new in `pixels`, all of the picture so far.
    #[inline(always)]
    fn add(&mut self, pixels: &[u32]) {
        if self.bits > 0 {
            for px in &pixels[self.end..] {
                self.colors[cache_index(*px, self.bits)] = *px;
            }
        }
        self.end = pixels.len();
    }
}

/// Fills `pixels` with copies of the first `distance` of them.
fn repeat(pixels: &mut [u32], distance: usize) {
    let length = pixels.len() - distance;
    if distance == 1 {
        let first = pixels[0];
        pixels.fill(first);
    } else if length <= distance {
        pixels.copy_within(..length, distance);
    } else {
        for at in distance..pixels.len() {
            pixels[at] = pixels[at - distance];
        }
    }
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
