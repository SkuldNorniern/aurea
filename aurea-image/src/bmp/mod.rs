//! BMP and bare DIB (the pixel block inside an ICO entry or on the Windows clipboard).
//!
//! Headers: OS/2 CORE (12), INFO (40), V2 (52), V3 (56), OS/2 2.x (64, without Huffman or RLE24),
//! V4 (108) and V5 (124). Colour space, gamma and embedded ICC data are ignored: pixels are read
//! as stored. Palette entries past the stored ones, and indices past `clrUsed`, read as opaque
//! black. A file cut short inside its pixel data is damaged.
//!
//! Alpha comes from an alpha mask, or from the fourth byte of a 32-bit `BI_RGB` pixel. Alpha
//! that is zero everywhere reads as opaque, since such files come from writers that left the
//! byte empty.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use crate::{Error, Limits, jpeg, png};
use alloc::boxed::Box;
use alloc::vec::Vec;

mod encode;
mod rle;

pub(crate) use encode::encode;

const RGB: u32 = 0;
const RLE8: u32 = 1;
const RLE4: u32 = 2;
const BITFIELDS: u32 = 3;
const JPEG: u32 = 4;
const PNG: u32 = 5;
const ALPHA_BITFIELDS: u32 = 6;

pub(crate) fn u16le(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let field = bytes.get(at..at + 2).ok_or(Error::Damaged)?;
    Ok(u32::from(u16::from_le_bytes([field[0], field[1]])))
}

pub(crate) fn u32le(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let field = bytes.get(at..at + 4).ok_or(Error::Damaged)?;
    Ok(u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

/// What a decoded DIB left behind for the caller.
pub(crate) struct Dib {
    pub width: u32,
    pub height: u32,
    /// The pixels carry their own transparency, so an ICO AND mask does not apply.
    pub alpha: bool,
    pub top_down: bool,
    /// Offset in the DIB just past the pixel rows.
    pub end: usize,
}

/// One colour channel cut from a 16 or 32-bit pixel by a contiguous mask.
#[derive(Clone, Copy)]
struct Channel {
    mask: u32,
    shift: u32,
    bits: u32,
    /// 8-bit values for every field value when the field is at most 8 bits wide.
    scaled: [u8; 256],
}

impl Channel {
    fn new(mask: u32, bpp: u16) -> Result<Self, Error> {
        let mut scaled = [0; 256];
        if mask == 0 {
            return Ok(Self {
                mask,
                shift: 0,
                bits: 0,
                scaled,
            });
        }
        let shift = mask.trailing_zeros();
        let field = mask >> shift;
        // contiguous ones only, and inside the pixel
        if field & (field.wrapping_add(1)) != 0 || (bpp == 16 && mask > 0xFFFF) {
            return Err(Error::Damaged);
        }
        let bits = field.count_ones();
        if bits <= 8 {
            for (value, slot) in scaled.iter_mut().enumerate().take(1 << bits) {
                *slot = ((value as u32 * 255 + field / 2) / field) as u8;
            }
        }
        Ok(Self {
            mask,
            shift,
            bits,
            scaled,
        })
    }

    #[inline]
    fn get(&self, pixel: u32, absent: u8) -> u8 {
        if self.mask == 0 {
            return absent;
        }
        let value = (pixel & self.mask) >> self.shift;
        if self.bits <= 8 {
            self.scaled[value as usize]
        } else {
            let max = u64::from(self.mask >> self.shift);
            ((u64::from(value) * 255 + max / 2) / max) as u8
        }
    }
}

/// How one row of file pixels becomes RGBA.
enum Conv {
    Palette(u16),
    Bgr,
    Bgrx,
    Bgra,
    Fields(Box<[Channel; 4]>, u16),
}

impl Conv {
    fn has_alpha(&self) -> bool {
        match self {
            Self::Bgra => true,
            Self::Fields(channels, _) => channels[3].mask != 0,
            _ => false,
        }
    }
}

/// Converts one file row into RGBA and returns the OR of the alpha bytes written.
fn convert_row(conv: &Conv, palette: &[[u8; 4]; 256], src: &[u8], dst: &mut [u8]) -> u8 {
    match conv {
        Conv::Palette(8) => {
            for (d, &index) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                d.copy_from_slice(&palette[usize::from(index)]);
            }
        }
        Conv::Palette(bpp) => {
            let bpp = u32::from(*bpp);
            let per = (8 / bpp) as usize;
            let mask = (1_u32 << bpp) - 1;
            for (x, d) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let shift = 8 - bpp * ((x % per) as u32 + 1);
                let index = (u32::from(src[x / per]) >> shift) & mask;
                d.copy_from_slice(&palette[index as usize]);
            }
        }
        Conv::Bgr => {
            for (d, s) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<3>().0)
            {
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
        }
        Conv::Bgrx | Conv::Bgra => {
            let opaque = matches!(conv, Conv::Bgrx);
            let mut alpha = 0;
            for (d, s) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0)
            {
                let v = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                // swap the red and blue bytes in one go
                let mut v = (v & 0xFF00_FF00) | ((v >> 16) & 0xFF) | ((v & 0xFF) << 16);
                if opaque {
                    v |= 0xFF00_0000;
                }
                alpha |= (v >> 24) as u8;
                d.copy_from_slice(&v.to_le_bytes());
            }
            return alpha;
        }
        Conv::Fields(channels, bpp) => {
            let step = usize::from(*bpp / 8);
            let mut alpha = 0;
            for (d, s) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.chunks_exact(step))
            {
                let pixel = if step == 2 {
                    u32::from(u16::from_le_bytes([s[0], s[1]]))
                } else {
                    u32::from_le_bytes([s[0], s[1], s[2], s[3]])
                };
                let a = channels[3].get(pixel, 255);
                alpha |= a;
                d.copy_from_slice(&[
                    channels[0].get(pixel, 0),
                    channels[1].get(pixel, 0),
                    channels[2].get(pixel, 0),
                    a,
                ]);
            }
            return alpha;
        }
    }
    0
}

/// True for "BM" followed, when the bytes reach it, by a header size this decoder knows.
pub(crate) fn sniff(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"BM") {
        return false;
    }
    match u32le(bytes, 14) {
        Ok(size) => matches!(size, 12 | 40 | 52 | 56 | 64 | 108 | 124),
        Err(_) => true,
    }
}

/// Decodes a BMP file into `out`.
pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    out: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    if bytes.len() < 18 || !bytes.starts_with(b"BM") {
        return Err(Error::Damaged);
    }
    // 0 and anything inside the headers mean "right after the headers"
    let start = (u32le(bytes, 10)? as usize).checked_sub(14);
    let dib = decode_dib(&bytes[14..], start, false, limits, out)?;
    Ok((dib.width, dib.height))
}

/// Decodes the DIB in `data` (header first, no file header). `bits_off` is where the pixels start
/// when the container says so. An `icon` DIB has a doubled height and a 32-bit alpha byte.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
pub(crate) fn decode_dib(
    data: &[u8],
    bits_off: Option<usize>,
    icon: bool,
    limits: &Limits,
    out: &mut Vec<u8>,
) -> Result<Dib, Error> {
    let size = u32le(data, 0)? as usize;
    let core = size == 12;
    let (width, signed_height, bpp, compression, clr_used);
    if core {
        width = u16le(data, 4)?;
        signed_height = i64::from(u16le(data, 6)?);
        bpp = u16le(data, 10)? as u16;
        compression = RGB;
        clr_used = 0;
    } else {
        if !matches!(size, 40 | 52 | 56 | 64 | 108 | 124) {
            return Err(Error::Unsupported);
        }
        let w = u32le(data, 4)? as i32;
        let h = u32le(data, 8)? as i32;
        if w <= 0 || h == i32::MIN {
            return Err(Error::Damaged);
        }
        width = w as u32;
        signed_height = i64::from(h);
        bpp = u16le(data, 14)? as u16;
        compression = u32le(data, 16)?;
        clr_used = u32le(data, 32)?;
    }
    let start_field = bits_off.filter(|&at| at >= size);

    if compression == PNG || compression == JPEG {
        let body = data
            .get(start_field.unwrap_or(size)..)
            .ok_or(Error::Damaged)?;
        let (width, height) = if compression == PNG {
            png::decode(body, limits, out)?
        } else {
            jpeg::decode(body, limits, out)?
        };
        return Ok(Dib {
            width,
            height,
            alpha: true,
            top_down: false,
            end: data.len(),
        });
    }

    let top_down = signed_height < 0;
    let mut height = signed_height.unsigned_abs() as u32;
    if icon {
        if !height.is_multiple_of(2) {
            return Err(Error::Damaged);
        }
        height /= 2;
    }
    let fields = compression == BITFIELDS || compression == ALPHA_BITFIELDS;
    let valid = match compression {
        RGB if core => matches!(bpp, 1 | 4 | 8 | 24),
        RGB => matches!(bpp, 1 | 2 | 4 | 8 | 16 | 24 | 32),
        RLE8 => bpp == 8,
        RLE4 => bpp == 4,
        BITFIELDS | ALPHA_BITFIELDS => matches!(bpp, 16 | 32) && size != 64,
        _ => return Err(Error::Unsupported),
    };
    if !valid {
        return Err(Error::Damaged);
    }
    let rle = compression == RLE8 || compression == RLE4;
    if rle && (top_down || icon) {
        return Err(Error::Damaged);
    }
    let count = limits.rgba_len(width, height)?;
    let (w, h) = (width as usize, height as usize);

    // masks, then the palette, then the pixels
    let mut at = size;
    let mut masks = if bpp == 16 {
        [0x7C00, 0x03E0, 0x001F, 0]
    } else {
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0]
    };
    if fields {
        if size == 40 {
            let n = if compression == ALPHA_BITFIELDS { 4 } else { 3 };
            for (i, mask) in masks.iter_mut().enumerate().take(n) {
                *mask = u32le(data, 40 + 4 * i)?;
            }
            at += 4 * n;
        } else {
            for (i, mask) in masks.iter_mut().enumerate().take(3) {
                *mask = u32le(data, 40 + 4 * i)?;
            }
            if size >= 56 {
                masks[3] = u32le(data, 52)?;
            }
        }
    } else if size >= 56 && bpp == 32 {
        masks[3] = u32le(data, 52)?;
    }
    // a 32-bit BI_RGB fourth byte is alpha, as browsers read it; all zero falls back to opaque
    if bpp == 32 && !fields && masks[3] == 0 {
        masks[3] = 0xFF00_0000;
    }

    let mut palette = [[0, 0, 0, 255]; 256];
    if bpp <= 8 {
        let max = 1_usize << bpp;
        let used = if clr_used == 0 {
            max
        } else {
            clr_used as usize
        };
        if used > max {
            return Err(Error::Damaged);
        }
        let entry = if core { 3 } else { 4 };
        let stored = data.get(at..at + used * entry).ok_or(Error::Damaged)?;
        for (slot, c) in palette.iter_mut().zip(stored.chunks_exact(entry)) {
            *slot = [c[2], c[1], c[0], 255];
        }
        at += used * entry;
    } else if !core {
        // an optimisation palette on a true-colour bitmap still sits before the pixels
        at = at.saturating_add((clr_used as usize).saturating_mul(4));
    }
    let start = start_field.unwrap_or(at);
    let pixels = data.get(start..).ok_or(Error::Damaged)?;

    let conv = match bpp {
        1 | 2 | 4 | 8 => Conv::Palette(bpp),
        24 => Conv::Bgr,
        32 if masks[..3] == [0x00FF_0000, 0x0000_FF00, 0x0000_00FF] && masks[3] == 0 => Conv::Bgrx,
        32 if masks[..3] == [0x00FF_0000, 0x0000_FF00, 0x0000_00FF] && masks[3] == 0xFF00_0000 => {
            Conv::Bgra
        }
        _ => Conv::Fields(
            Box::new([
                Channel::new(masks[0], bpp)?,
                Channel::new(masks[1], bpp)?,
                Channel::new(masks[2], bpp)?,
                Channel::new(masks[3], bpp)?,
            ]),
            bpp,
        ),
    };

    let (src, end) = if rle {
        (pixels, data.len())
    } else {
        let stride = (w * usize::from(bpp)).div_ceil(32) * 4;
        let need = stride.checked_mul(h).ok_or(Error::TooLarge)?;
        (pixels.get(..need).ok_or(Error::Damaged)?, start + need)
    };

    out.clear();
    out.try_reserve_exact(count).map_err(|_| Error::TooLarge)?;
    out.resize(count, 0);

    if rle {
        rle::decode(src, compression == RLE4, &palette, w, h, out)?;
        return Ok(Dib {
            width,
            height,
            alpha: true,
            top_down,
            end,
        });
    }

    let stride = src.len() / h;
    let mut alpha_or = 0;
    for (file_row, row) in src.chunks_exact(stride).enumerate() {
        let y = if top_down { file_row } else { h - 1 - file_row };
        let dst = &mut out[y * w * 4..(y + 1) * w * 4];
        alpha_or |= convert_row(&conv, &palette, row, dst);
    }
    let alpha = conv.has_alpha() && alpha_or != 0;
    if conv.has_alpha() && !alpha {
        for pixel in out.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    Ok(Dib {
        width,
        height,
        alpha,
        top_down,
        end,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Format, Image, decode as decode_top, encode_bmp, sniff};
    use alloc::vec;

    /// Builds a DIB from the format rules. `header` is the header size; `masks` are R, G, B, A.
    pub(crate) struct Dib1 {
        pub width: i32,
        pub height: i32,
        pub bpp: u16,
        pub compression: u32,
        pub header: usize,
        pub palette: Vec<[u8; 3]>,
        pub clr_used: u32,
        pub masks: [u32; 4],
        pub pixels: Vec<u8>,
    }

    impl Default for Dib1 {
        fn default() -> Self {
            Self {
                width: 1,
                height: 1,
                bpp: 24,
                compression: RGB,
                header: 40,
                palette: Vec::new(),
                clr_used: 0,
                masks: [0; 4],
                pixels: Vec::new(),
            }
        }
    }

    impl Dib1 {
        pub(crate) fn dib(&self) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&(self.header as u32).to_le_bytes());
            if self.header == 12 {
                out.extend_from_slice(&(self.width as u16).to_le_bytes());
                out.extend_from_slice(&(self.height as u16).to_le_bytes());
                out.extend_from_slice(&1_u16.to_le_bytes());
                out.extend_from_slice(&self.bpp.to_le_bytes());
            } else {
                out.extend_from_slice(&self.width.to_le_bytes());
                out.extend_from_slice(&self.height.to_le_bytes());
                out.extend_from_slice(&1_u16.to_le_bytes());
                out.extend_from_slice(&self.bpp.to_le_bytes());
                out.extend_from_slice(&self.compression.to_le_bytes());
                out.extend_from_slice(&[0; 12]);
                out.extend_from_slice(&self.clr_used.to_le_bytes());
                out.extend_from_slice(&0_u32.to_le_bytes());
                out.resize(self.header.max(40), 0);
                if self.header >= 52 {
                    for (i, mask) in self.masks.iter().enumerate().take(3) {
                        out[40 + 4 * i..44 + 4 * i].copy_from_slice(&mask.to_le_bytes());
                    }
                }
                if self.header >= 56 {
                    out[52..56].copy_from_slice(&self.masks[3].to_le_bytes());
                }
                if self.header == 40
                    && (self.compression == BITFIELDS || self.compression == ALPHA_BITFIELDS)
                {
                    let n = if self.compression == BITFIELDS { 3 } else { 4 };
                    for mask in &self.masks[..n] {
                        out.extend_from_slice(&mask.to_le_bytes());
                    }
                }
            }
            for c in &self.palette {
                out.extend_from_slice(&[c[0], c[1], c[2]]);
                if self.header != 12 {
                    out.push(0);
                }
            }
            out.extend_from_slice(&self.pixels);
            out
        }

        pub(crate) fn file(&self) -> Vec<u8> {
            let dib = self.dib();
            let pixels_at = 14 + dib.len() - self.pixels.len();
            let mut out = b"BM".to_vec();
            out.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
            out.extend_from_slice(&0_u32.to_le_bytes());
            out.extend_from_slice(&(pixels_at as u32).to_le_bytes());
            out.extend_from_slice(&dib);
            out
        }
    }

    /// Rows padded to four bytes each.
    pub(crate) fn rows(rows: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for row in rows {
            out.extend_from_slice(row);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        out
    }

    fn decode_all(bytes: &[u8]) -> Result<Image, Error> {
        decode_top(bytes, &Limits::default())
    }

    #[test]
    fn rgb24_bottom_up_with_padding() {
        // 3 x 2: file rows run bottom first; BGR order; rows padded from 9 to 12 bytes
        let file = Dib1 {
            width: 3,
            height: 2,
            pixels: rows(&[
                &[3, 2, 1, 6, 5, 4, 9, 8, 7],
                &[30, 20, 10, 60, 50, 40, 90, 80, 70],
            ]),
            ..Dib1::default()
        }
        .file();
        let image = decode_all(&file).unwrap();
        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(
            image.pixels,
            [
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, //
                1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255
            ]
        );
    }

    #[test]
    fn negative_height_is_top_down() {
        let rows_bytes = rows(&[&[3, 2, 1], &[30, 20, 10]]);
        let down = Dib1 {
            height: -2,
            pixels: rows_bytes.clone(),
            ..Dib1::default()
        }
        .file();
        let up = Dib1 {
            height: 2,
            pixels: rows_bytes,
            ..Dib1::default()
        }
        .file();
        let (down, up) = (decode_all(&down).unwrap(), decode_all(&up).unwrap());
        assert_eq!(down.pixels[..4], [1, 2, 3, 255]);
        assert_eq!(up.pixels[..4], [10, 20, 30, 255]);
    }

    #[test]
    fn core_header_has_three_byte_palette() {
        let file = Dib1 {
            width: 2,
            height: 1,
            bpp: 1,
            header: 12,
            palette: vec![[1, 2, 3], [4, 5, 6]],
            pixels: rows(&[&[0b0100_0000]]),
            ..Dib1::default()
        }
        .file();
        let image = decode_all(&file).unwrap();
        // palette entries are B, G, R
        assert_eq!(image.pixels, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn palettes_at_every_depth() {
        for bpp in [1_u16, 2, 4, 8] {
            let colours = 1_usize << bpp;
            let palette: Vec<[u8; 3]> = (0..colours).map(|i| [i as u8, 0, 0]).collect();
            // one pixel per palette index, in a row, packed from the high bits
            let width = colours.min(16);
            let mut row = vec![0_u8; (width * usize::from(bpp)).div_ceil(8)];
            for x in 0..width {
                let bit = x * usize::from(bpp);
                row[bit / 8] |= (x as u8) << (8 - usize::from(bpp) - bit % 8);
            }
            let file = Dib1 {
                width: width as i32,
                bpp,
                palette,
                pixels: rows(&[&row]),
                ..Dib1::default()
            }
            .file();
            let image = decode_all(&file).unwrap();
            for x in 0..width {
                assert_eq!(
                    image.pixels[x * 4..x * 4 + 4],
                    [0, 0, x as u8, 255],
                    "{bpp}"
                );
            }
        }
    }

    #[test]
    fn index_past_the_palette_is_black() {
        let file = Dib1 {
            width: 2,
            bpp: 8,
            palette: vec![[9, 9, 9]],
            clr_used: 1,
            pixels: rows(&[&[0, 200]]),
            ..Dib1::default()
        }
        .file();
        let image = decode_all(&file).unwrap();
        assert_eq!(image.pixels, [9, 9, 9, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn sixteen_bit_defaults_to_555_and_scales_to_the_ends() {
        let pixel = |r: u16, g: u16, b: u16| ((r << 10) | (g << 5) | b).to_le_bytes();
        let mut row = Vec::new();
        row.extend_from_slice(&pixel(31, 0, 16));
        row.extend_from_slice(&pixel(0, 31, 0));
        let file = Dib1 {
            width: 2,
            bpp: 16,
            pixels: rows(&[&row]),
            ..Dib1::default()
        }
        .file();
        let image = decode_all(&file).unwrap();
        assert_eq!(image.pixels, [255, 0, 132, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn bitfield_565_and_wide_masks() {
        let v = 0xF81F_u16;
        let file = Dib1 {
            bpp: 16,
            compression: BITFIELDS,
            masks: [0xF800, 0x07E0, 0x001F, 0],
            pixels: rows(&[&v.to_le_bytes()]),
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_all(&file).unwrap().pixels, [255, 0, 255, 255]);
        // 10-bit colour, 2-bit alpha in a 32-bit pixel: the largest field value is 255
        let pixel = (3_u32 << 30) | (1023 << 20) | (512 << 10);
        let file = Dib1 {
            bpp: 32,
            compression: ALPHA_BITFIELDS,
            masks: [0x3FF0_0000, 0x000F_FC00, 0x0000_03FF, 0xC000_0000],
            pixels: pixel.to_le_bytes().to_vec(),
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_all(&file).unwrap().pixels, [255, 128, 0, 255]);
    }

    #[test]
    fn non_contiguous_mask_is_damaged() {
        let file = Dib1 {
            bpp: 16,
            compression: BITFIELDS,
            masks: [0x0F0F, 0x00F0, 0xF000, 0],
            pixels: rows(&[&[0, 0]]),
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_all(&file), Err(Error::Damaged));
    }

    #[test]
    fn alpha_mask_is_used_unless_it_is_zero_everywhere() {
        let make = |alpha: u8| {
            Dib1 {
                bpp: 32,
                compression: BITFIELDS,
                header: 108,
                masks: [0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000],
                pixels: vec![3, 2, 1, alpha],
                ..Dib1::default()
            }
            .file()
        };
        assert_eq!(decode_all(&make(77)).unwrap().pixels, [1, 2, 3, 77]);
        assert_eq!(decode_all(&make(0)).unwrap().pixels, [1, 2, 3, 255]);
    }

    #[test]
    fn a_plain_32_bit_fourth_byte_is_alpha_unless_zero_everywhere() {
        let make = |alpha: u8| {
            Dib1 {
                bpp: 32,
                pixels: vec![3, 2, 1, alpha],
                ..Dib1::default()
            }
            .file()
        };
        assert_eq!(decode_all(&make(77)).unwrap().pixels, [1, 2, 3, 77]);
        assert_eq!(decode_all(&make(0)).unwrap().pixels, [1, 2, 3, 255]);
    }

    #[test]
    fn rle8_runs_deltas_and_absolute_runs() {
        // 4 x 3, bottom line first: a run of 2 then skip 1 (delta) then 1 pixel; next line
        // absolute run of 3 (padded); next line a run of 4
        let stream = [
            2, 1, 0, 2, 1, 0, 1, 2, 0, 0, // line 0: x0,x1 = 1; delta right 1; x3 = 2
            0, 3, 2, 1, 2, 0, 0, 0, // line 1: absolute 2,1,2 (+pad byte)
            4, 1, 0, 1, // line 2: x0..x3 = 1, end of bitmap
        ];
        let file = Dib1 {
            width: 4,
            height: 3,
            bpp: 8,
            compression: RLE8,
            palette: vec![[0, 0, 0], [0, 0, 255], [0, 255, 0]],
            clr_used: 3,
            pixels: stream.to_vec(),
            ..Dib1::default()
        }
        .file();
        let image = decode_all(&file).unwrap();
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let clear = [0, 0, 0, 0];
        let line = |p: [[u8; 4]; 4]| p.concat();
        // output is top first, so the last stream line comes first
        let mut want = line([red; 4]);
        want.extend(line([green, red, green, clear]));
        want.extend(line([red, red, clear, green]));
        assert_eq!(image.pixels, want);
    }

    #[test]
    fn rle4_packs_two_pixels_a_byte() {
        // 8 x 1: run of 3 alternating 1,2, then an absolute run of 5 (3 bytes + a pad byte)
        let stream = [3, 0x12, 0, 5, 0x21, 0x12, 0x10, 0, 0, 1];
        let file = Dib1 {
            width: 8,
            bpp: 4,
            compression: RLE4,
            palette: vec![[0, 0, 0], [0, 0, 255], [0, 255, 0]],
            clr_used: 3,
            pixels: stream.to_vec(),
            ..Dib1::default()
        }
        .file();
        let image = decode_all(&file).unwrap();
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let want = [red, green, red, green, red, red, green, red];
        assert_eq!(image.pixels, want.concat());
    }

    #[test]
    fn rle_cannot_be_top_down() {
        let file = Dib1 {
            height: -1,
            bpp: 8,
            compression: RLE8,
            pixels: vec![0, 1],
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_all(&file), Err(Error::Damaged));
    }

    #[test]
    fn huge_claims_stop_at_the_limits() {
        let file = Dib1 {
            width: 100_000,
            height: 100_000,
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_all(&file), Err(Error::TooLarge));
        let small = Limits {
            max_pixels: 4,
            ..Limits::default()
        };
        let file = Dib1 {
            width: 3,
            height: 3,
            pixels: vec![0; 36],
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_top(&file, &small), Err(Error::TooLarge));
        // a big claim over a tiny file is damaged without allocating the pixels
        let file = Dib1 {
            width: 16_000,
            height: 16_000,
            ..Dib1::default()
        }
        .file();
        assert_eq!(decode_all(&file), Err(Error::Damaged));
    }

    #[test]
    fn encode_round_trips() {
        let mut state = 12345_u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        for (width, height) in [(1, 1), (3, 5), (17, 4)] {
            let pixels: Vec<u8> = (0..width * height * 4).map(|_| next()).collect();
            let image = Image {
                width,
                height,
                pixels,
            };
            let bmp = encode_bmp(&image).unwrap();
            assert_eq!(sniff(&bmp), Some(Format::Bmp));
            let back = decode_all(&bmp).unwrap();
            // an image with every alpha zero comes back opaque, which random bytes avoid
            assert_eq!(back, image);
        }
    }

    #[test]
    fn encode_rejects_bad_images() {
        let bad = |width, height, len| Image {
            width,
            height,
            pixels: vec![0; len],
        };
        assert_eq!(encode_bmp(&bad(0, 1, 0)), Err(Error::Damaged));
        assert_eq!(encode_bmp(&bad(2, 1, 4)), Err(Error::Damaged));
    }

    #[test]
    fn damaged_input_never_panics() {
        let rle = Dib1 {
            width: 4,
            height: 2,
            bpp: 8,
            compression: RLE8,
            palette: vec![[0, 0, 0], [0, 0, 255]],
            clr_used: 2,
            pixels: vec![2, 1, 0, 2, 1, 0, 0, 3, 1, 0, 1, 0, 0, 1],
            ..Dib1::default()
        }
        .file();
        let samples = [
            Dib1 {
                width: 3,
                height: 2,
                pixels: rows(&[&[1; 9], &[2; 9]]),
                ..Dib1::default()
            }
            .file(),
            Dib1 {
                width: 5,
                bpp: 4,
                palette: vec![[1, 2, 3]; 16],
                pixels: rows(&[&[0x12, 0x34, 0x50]]),
                ..Dib1::default()
            }
            .file(),
            Dib1 {
                width: 2,
                bpp: 32,
                compression: BITFIELDS,
                header: 108,
                masks: [0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000],
                pixels: vec![1; 8],
                ..Dib1::default()
            }
            .file(),
            Dib1 {
                width: 2,
                bpp: 16,
                compression: BITFIELDS,
                masks: [0xF800, 0x07E0, 0x001F, 0],
                pixels: vec![1; 4],
                ..Dib1::default()
            }
            .file(),
            rle,
            encode_bmp(&Image {
                width: 2,
                height: 2,
                pixels: vec![9; 16],
            })
            .unwrap(),
        ];
        for sample in &samples {
            assert!(decode_all(sample).is_ok(), "sample decodes");
            for cut in 0..sample.len() {
                let _ = decode_all(&sample[..cut]);
            }
            for at in 0..sample.len() {
                for value in [0x00, 0x01, 0x7F, 0x80, 0xFF] {
                    let mut copy = sample.clone();
                    copy[at] = value;
                    let _ = decode_all(&copy);
                }
            }
        }
    }
}
