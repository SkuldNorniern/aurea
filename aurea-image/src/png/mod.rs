//! PNG and APNG: every colour type and bit depth, Adam7 interlacing and tRNS transparency,
//! expanded to straight RGBA8. The chunk CRCs are not checked; the zlib stream is.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

mod apng;
mod encode;
mod filter;

pub(crate) use apng::Reader;
pub use encode::encode;

use crate::{Error, Limits};
use alloc::vec::Vec;
use aurea_compress::zlib::inflate;
use core::{array, mem};

#[derive(Clone, Copy)]
struct Header {
    width: u32,
    height: u32,
    depth: u8,
    colour: u8,
    interlaced: bool,
}

impl Header {
    fn channels(self) -> usize {
        match self.colour {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        }
    }

    /// Bytes per pixel, rounded up to whole bytes. The filters look this far back.
    fn bytes_per_pixel(self) -> usize {
        (self.channels() * usize::from(self.depth)).div_ceil(8)
    }
}

/// One pass of the image: pixels `x0 + i * dx` by `y0 + j * dy` for `i < width`, `j < height`.
#[derive(Clone, Copy)]
struct Pass {
    x0: usize,
    y0: usize,
    dx: usize,
    dy: usize,
    width: usize,
    height: usize,
}

const ADAM7: [(usize, usize, usize, usize); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

impl Pass {
    fn of(header: Header) -> Vec<Self> {
        let (width, height) = (header.width as usize, header.height as usize);
        let whole = |x0, y0, dx, dy| Pass {
            x0,
            y0,
            dx,
            dy,
            width: if width > x0 {
                (width - x0).div_ceil(dx)
            } else {
                0
            },
            height: if height > y0 {
                (height - y0).div_ceil(dy)
            } else {
                0
            },
        };
        if header.interlaced {
            ADAM7
                .iter()
                .map(|&(x0, y0, dx, dy)| whole(x0, y0, dx, dy))
                .filter(|pass| pass.width > 0 && pass.height > 0)
                .collect()
        } else {
            alloc::vec![whole(0, 0, 1, 1)]
        }
    }

    fn stride(self, header: Header) -> usize {
        (self.width * header.channels() * usize::from(header.depth)).div_ceil(8)
    }
}

/// Filtered scanline bytes the header implies, summed over the passes; `None` past `usize`.
fn raw_len(header: Header) -> Option<usize> {
    Pass::of(header).iter().try_fold(0usize, |sum, pass| {
        let bits = pass
            .width
            .checked_mul(header.channels())?
            .checked_mul(usize::from(header.depth))?;
        let row = bits.div_ceil(8).checked_add(1)?;
        sum.checked_add(pass.height.checked_mul(row)?)
    })
}

/// The chunks of a PNG file as tag and body, up to IEND. A chunk cut short is `Damaged`.
struct Chunks<'a> {
    bytes: &'a [u8],
    at: usize,
}

fn chunks(bytes: &[u8]) -> Chunks<'_> {
    Chunks { bytes, at: 8 }
}

impl<'a> Iterator for Chunks<'a> {
    type Item = Result<(&'a [u8], &'a [u8]), Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (head, rest) = self.bytes.get(self.at..)?.split_first_chunk::<8>()?;
        let tag = &self.bytes[self.at + 4..self.at + 8];
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(body) = rest.get(..length) else {
            self.at = self.bytes.len();
            return Some(Err(Error::Damaged));
        };
        if tag == b"IEND" {
            self.at = self.bytes.len();
            return None;
        }
        self.at += 12 + length;
        Some(Ok((tag, body)))
    }
}

/// The EXIF data of a PNG.
pub(crate) fn exif(bytes: &[u8]) -> Option<&[u8]> {
    chunks(bytes)
        .map_while(Result::ok)
        .find_map(|(tag, body)| (tag == b"eXIf").then_some(body))
}

pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    out: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let mut header = None;
    let mut palette: &[u8] = &[];
    let mut transparency: &[u8] = &[];
    let mut compressed = Vec::new();
    let mut animated = false;
    for chunk in chunks(bytes) {
        // the frames after an APNG's default image are not this call's to read
        if animated && !compressed.is_empty() && !matches!(chunk, Ok((b"IDAT", _))) {
            break;
        }
        let (tag, body) = chunk?;
        match tag {
            b"IHDR" => header = Some(parse_header(body, limits)?),
            b"PLTE" => palette = body,
            b"tRNS" => transparency = body,
            b"acTL" => animated = true,
            b"IDAT" => compressed.extend_from_slice(body),
            _ => {}
        }
    }
    let header = header.ok_or(Error::Damaged)?;
    decode_pixels(header, palette, transparency, &compressed, limits, out)
}

/// Inflates and unfilters one image's data into `out`, whose size is the header's.
fn decode_pixels(
    header: Header,
    palette: &[u8],
    transparency: &[u8],
    compressed: &[u8],
    limits: &Limits,
    out: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    if header.colour == 3 && palette.is_empty() {
        return Err(Error::Damaged);
    }
    let rgba = limits.rgba_len(header.width, header.height)?;
    let mut raw = Vec::new();
    // the strides below are this sum's parts, so they fit too
    let raw_len = raw_len(header).ok_or(Error::TooLarge)?;
    inflate(compressed, raw_len, &mut raw)?;
    out.clear();
    out.try_reserve_exact(rgba).map_err(|_| Error::TooLarge)?;
    out.resize(rgba, 0);
    if !header.interlaced {
        whole_rows(&mut raw, header, palette, transparency, out)?;
        return Ok((header.width, header.height));
    }
    let mut cursor = 0;
    for pass in Pass::of(header) {
        let stride = pass.stride(header);
        let mut above = alloc::vec![0u8; stride];
        let mut row = alloc::vec![0u8; stride];
        let bpp = header.bytes_per_pixel();
        for line in 0..pass.height {
            let kind = *raw.get(cursor).ok_or(Error::Damaged)?;
            row.copy_from_slice(
                raw.get(cursor + 1..cursor + 1 + stride)
                    .ok_or(Error::Damaged)?,
            );
            cursor += 1 + stride;
            filter::unfilter(kind, &mut row, &above, bpp)?;
            for column in 0..pass.width {
                let x = pass.x0 + column * pass.dx;
                let y = pass.y0 + line * pass.dy;
                let at = (y * header.width as usize + x) * 4;
                let pixel = expand(&row, column, header, palette, transparency);
                out[at..at + 4].copy_from_slice(&pixel);
            }
            mem::swap(&mut above, &mut row);
        }
    }
    Ok((header.width, header.height))
}

/// A non-interlaced image: each row is unfiltered in place against the one above, then goes to
/// `out`. 8-bit RGBA is a copy, 8-bit RGB without a key fills in alpha.
fn whole_rows(
    raw: &mut [u8],
    header: Header,
    palette: &[u8],
    transparency: &[u8],
    out: &mut [u8],
) -> Result<(), Error> {
    let width = header.width as usize;
    let stride = (width * header.channels() * usize::from(header.depth)).div_ceil(8);
    let bpp = header.bytes_per_pixel();
    let blank = alloc::vec![0u8; stride];
    // one byte a pixel: all it can be, once
    let colors: Option<[[u8; 4]; 256]> = matches!((header.colour, header.depth), (0 | 3, 8))
        .then(|| array::from_fn(|value| expand(&[value as u8], 0, header, palette, transparency)));
    let mut done = 0;
    for (y, target) in out.chunks_exact_mut(width * 4).enumerate() {
        let (before, line) = raw.split_at_mut(done);
        let line = line.get_mut(..stride + 1).ok_or(Error::Damaged)?;
        let above = if y == 0 {
            &blank[..]
        } else {
            &before[done - stride..]
        };
        let (kind, row) = line.split_first_mut().ok_or(Error::Damaged)?;
        filter::unfilter(*kind, row, above, bpp)?;
        match (&colors, header.colour, header.depth) {
            (Some(colors), ..) => {
                for (pixel, &value) in target.as_chunks_mut::<4>().0.iter_mut().zip(&*row) {
                    *pixel = colors[usize::from(value)];
                }
            }
            (_, 6, 8) => target.copy_from_slice(row),
            (_, 2, 8) if transparency.is_empty() => {
                let (pixels, _) = target.as_chunks_mut::<4>();
                let (rgb, _) = row.as_chunks::<3>();
                for (pixel, &[r, g, b]) in pixels.iter_mut().zip(rgb) {
                    *pixel = [r, g, b, 255];
                }
            }
            _ => {
                for (column, pixel) in target.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *pixel = expand(row, column, header, palette, transparency);
                }
            }
        }
        done += stride + 1;
    }
    Ok(())
}

fn parse_header(body: &[u8], limits: &Limits) -> Result<Header, Error> {
    if body.len() < 13 {
        return Err(Error::Damaged);
    }
    let header = Header {
        width: u32::from_be_bytes([body[0], body[1], body[2], body[3]]),
        height: u32::from_be_bytes([body[4], body[5], body[6], body[7]]),
        depth: body[8],
        colour: body[9],
        interlaced: match body[12] {
            0 => false,
            1 => true,
            _ => return Err(Error::Damaged),
        },
    };
    if body[10] != 0 || body[11] != 0 {
        return Err(Error::Damaged);
    }
    let valid = match header.colour {
        0 => matches!(header.depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(header.depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(header.depth, 8 | 16),
        _ => false,
    };
    if !valid {
        return Err(Error::Damaged);
    }
    limits.rgba_len(header.width, header.height)?;
    Ok(header)
}

/// The sample at `index` of an unfiltered scanline, at the image's bit depth.
fn sample(row: &[u8], depth: u8, index: usize) -> u16 {
    match depth {
        16 => u16::from_be_bytes([row[2 * index], row[2 * index + 1]]),
        8 => u16::from(row[index]),
        _ => {
            let per_byte = 8 / usize::from(depth);
            let shift = 8 - usize::from(depth) * (index % per_byte + 1);
            let mask = (1u16 << depth) - 1;
            (u16::from(row[index / per_byte]) >> shift) & mask
        }
    }
}

/// An 8-bit channel from a sample. Sub-byte depths scale to the full range, 16-bit keeps the
/// high byte.
fn channel(value: u16, depth: u8) -> u8 {
    match depth {
        16 => (value >> 8) as u8,
        8 => value as u8,
        _ => (u32::from(value) * 255 / ((1u32 << depth) - 1)) as u8,
    }
}

/// The RGBA8 of pixel `index` in an unfiltered scanline.
fn expand(
    row: &[u8],
    index: usize,
    header: Header,
    palette: &[u8],
    transparency: &[u8],
) -> [u8; 4] {
    let depth = header.depth;
    let key = |at: usize| {
        transparency
            .get(at..at + 2)
            .map(|k| u16::from_be_bytes([k[0], k[1]]))
    };
    let at = index * header.channels();
    let s = |offset: usize| sample(row, depth, at + offset);
    match header.colour {
        0 => {
            let value = s(0);
            let alpha = if key(0) == Some(value) { 0 } else { 255 };
            let grey = channel(value, depth);
            [grey, grey, grey, alpha]
        }
        2 => {
            let (r, g, b) = (s(0), s(1), s(2));
            let keyed = key(0) == Some(r) && key(2) == Some(g) && key(4) == Some(b);
            [
                channel(r, depth),
                channel(g, depth),
                channel(b, depth),
                if keyed { 0 } else { 255 },
            ]
        }
        3 => {
            let entry = usize::from(s(0));
            let alpha = transparency.get(entry).copied().unwrap_or(255);
            match palette.get(entry * 3..entry * 3 + 3) {
                Some(rgb) => [rgb[0], rgb[1], rgb[2], alpha],
                None => [0, 0, 0, alpha],
            }
        }
        4 => {
            let grey = channel(s(0), depth);
            [grey, grey, grey, channel(s(1), depth)]
        }
        _ => [
            channel(s(0), depth),
            channel(s(1), depth),
            channel(s(2), depth),
            channel(s(3), depth),
        ],
    }
}
