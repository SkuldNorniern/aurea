//! ICO and CUR: a directory of entries, each a PNG or a DIB with a doubled height (the colour
//! image, then a 1-bit AND mask). The mask only decides transparency when the colour image has no
//! alpha of its own. Sizes come from the entry data, not the directory bytes, which writers often
//! get wrong. An AND mask that is missing or cut short leaves the image opaque.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use crate::bmp::{self, u16le, u32le};
use crate::{Error, Image, Limits, png};
use alloc::vec::Vec;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// Directory sizes past this are not an icon file.
const MAX_ENTRIES: usize = 1024;

/// One image of an ICO or CUR file.
///
/// ```
/// use aurea_image::{decode_icon_entries, Limits};
///
/// // A 1x1 icon holding a 32-bit DIB: the colour pixel, then a one-row AND mask.
/// let mut ico = vec![0, 0, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 32, 0];
/// let dib_len = 40 + 4 + 4;
/// ico.extend_from_slice(&(dib_len as u32).to_le_bytes());
/// ico.extend_from_slice(&22_u32.to_le_bytes());
/// ico.extend_from_slice(&40_u32.to_le_bytes());
/// ico.extend_from_slice(&1_i32.to_le_bytes());
/// ico.extend_from_slice(&2_i32.to_le_bytes());
/// ico.extend_from_slice(&[1, 0, 32, 0]);
/// ico.extend_from_slice(&[0; 24]);
/// ico.extend_from_slice(&[0, 0, 255, 255]);
/// ico.extend_from_slice(&[0; 4]);
///
/// let entries = decode_icon_entries(&ico, &Limits::default()).unwrap();
/// assert_eq!(entries[0].image.pixels, [255, 0, 0, 255]);
/// assert_eq!(entries[0].hotspot, None);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IconEntry {
    /// The decoded pixels.
    pub image: Image,
    /// Where a cursor points, from a CUR file. `None` for an icon.
    pub hotspot: Option<(u16, u16)>,
    /// Bits per pixel the entry is stored with.
    pub bits_per_pixel: u16,
}

/// Where one entry sits in the file and what its data says about itself.
struct Slot<'a> {
    data: &'a [u8],
    hotspot: Option<(u16, u16)>,
    width: u32,
    height: u32,
    depth: u16,
}

/// True when `bytes` opens like an ICO or CUR directory.
pub(crate) fn sniff(bytes: &[u8]) -> bool {
    let (Ok(0), Ok(1 | 2), Ok(count)) = (u16le(bytes, 0), u16le(bytes, 2), u16le(bytes, 4)) else {
        return false;
    };
    let count = count as usize;
    if count == 0 || count > MAX_ENTRIES {
        return false;
    }
    // the first image cannot start inside the directory
    match (u32le(bytes, 6 + 12), u32le(bytes, 6 + 8)) {
        (Ok(offset), Ok(size)) => size > 0 && offset as usize >= 6 + 16 * count,
        _ => true,
    }
}

fn slots<'a>(bytes: &'a [u8], limits: &Limits) -> Result<Vec<Slot<'a>>, Error> {
    if !sniff(bytes) {
        return Err(Error::NotAnImage);
    }
    let cursor = u16le(bytes, 2)? == 2;
    let count = u16le(bytes, 4)? as usize;
    if count > limits.max_frames {
        return Err(Error::TooManyFrames);
    }
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(count)
        .map_err(|_| Error::TooLarge)?;
    for index in 0..count {
        let entry = 6 + 16 * index;
        let size = u32le(bytes, entry + 8)? as usize;
        let offset = u32le(bytes, entry + 12)? as usize;
        let end = offset.checked_add(size).ok_or(Error::Damaged)?;
        let data = bytes.get(offset..end).ok_or(Error::Damaged)?;
        let hotspot = if cursor {
            Some((
                u16le(bytes, entry + 4)? as u16,
                u16le(bytes, entry + 6)? as u16,
            ))
        } else {
            None
        };
        let (width, height, depth) = measure(data)?;
        slots.push(Slot {
            data,
            hotspot,
            width,
            height,
            depth,
        });
    }
    Ok(slots)
}

/// Width, height and bits per pixel of an entry, read from its own header.
fn measure(data: &[u8]) -> Result<(u32, u32, u16), Error> {
    if data.starts_with(&PNG_SIGNATURE) {
        let field = |at| {
            data.get(at..at + 4)
                .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
                .ok_or(Error::Damaged)
        };
        let bit_depth = u16::from(*data.get(24).ok_or(Error::Damaged)?);
        let channels = match data.get(25).ok_or(Error::Damaged)? {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            6 => 4,
            _ => return Err(Error::Damaged),
        };
        return Ok((field(16)?, field(20)?, bit_depth * channels));
    }
    if u32le(data, 0)? == 12 {
        return Ok((
            u16le(data, 4)?,
            u16le(data, 6)? / 2,
            u16le(data, 10)? as u16,
        ));
    }
    let width = u32le(data, 4)? as i32;
    let height = u32le(data, 8)? as i32;
    Ok((
        width.unsigned_abs(),
        height.unsigned_abs() / 2,
        u16le(data, 14)? as u16,
    ))
}

/// Decodes one entry into `out` and returns its size.
fn decode_slot(slot: &Slot, limits: &Limits, out: &mut Vec<u8>) -> Result<(u32, u32), Error> {
    if slot.data.starts_with(&PNG_SIGNATURE) {
        return png::decode(slot.data, limits, out);
    }
    let dib = bmp::decode_dib(slot.data, None, true, limits, out)?;
    if !dib.alpha {
        apply_mask(slot.data, &dib, out);
    }
    Ok((dib.width, dib.height))
}

/// Clears the pixels the AND mask after the colour rows marks. No mask leaves them alone.
fn apply_mask(data: &[u8], dib: &bmp::Dib, out: &mut [u8]) {
    let (width, height) = (dib.width as usize, dib.height as usize);
    let stride = width.div_ceil(32) * 4;
    let Some(mask) = stride
        .checked_mul(height)
        .and_then(|len| data.get(dib.end..dib.end.checked_add(len)?))
    else {
        return;
    };
    for (file_row, bits) in mask.chunks_exact(stride).enumerate() {
        let y = if dib.top_down {
            file_row
        } else {
            height - 1 - file_row
        };
        let row = &mut out[y * width * 4..(y + 1) * width * 4];
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if bits[x / 8] >> (7 - x % 8) & 1 != 0 {
                pixel.fill(0);
            }
        }
    }
}

/// Decodes the largest entry, by pixels and then by bit depth. The first wins a tie.
pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    out: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let slots = slots(bytes, limits)?;
    let mut best: Option<&Slot> = None;
    for slot in &slots {
        let key = |s: &Slot| (u64::from(s.width) * u64::from(s.height), s.depth);
        if best.is_none_or(|b| key(slot) > key(b)) {
            best = Some(slot);
        }
    }
    decode_slot(best.ok_or(Error::Damaged)?, limits, out)
}

/// Decodes every entry in file order.
pub(crate) fn decode_entries(bytes: &[u8], limits: &Limits) -> Result<Vec<IconEntry>, Error> {
    let slots = slots(bytes, limits)?;
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(slots.len())
        .map_err(|_| Error::TooLarge)?;
    let mut total = 0_usize;
    for slot in &slots {
        // refuse before decoding what the cap would refuse after
        let planned = limits.rgba_len(slot.width, slot.height)?;
        if total.saturating_add(planned) > limits.max_total_bytes {
            return Err(Error::TooLarge);
        }
        let mut pixels = Vec::new();
        let (width, height) = decode_slot(slot, limits, &mut pixels)?;
        total = total.saturating_add(pixels.len());
        if total > limits.max_total_bytes {
            return Err(Error::TooLarge);
        }
        entries.push(IconEntry {
            image: Image {
                width,
                height,
                pixels,
            },
            hotspot: slot.hotspot,
            bits_per_pixel: slot.depth,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bmp::tests::{Dib1, rows};
    use crate::{decode as decode_any, decode_icon_entries, encode_png};
    use alloc::vec;

    /// An ICO or CUR holding `entries`, each with its hotspot or planes/bpp fields.
    fn container(kind: u16, entries: &[(&[u8], u16, u16)]) -> Vec<u8> {
        let mut out = vec![0, 0];
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * entries.len();
        for (data, a, b) in entries {
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += data.len();
        }
        for (data, _, _) in entries {
            out.extend_from_slice(data);
        }
        out
    }

    /// A DIB `width` by `height` (doubled in the header) with the given colour rows and AND rows.
    fn icon_dib(bpp: u16, width: i32, height: i32, colour: &[u8], and: &[u8]) -> Vec<u8> {
        let mut pixels = colour.to_vec();
        pixels.extend_from_slice(and);
        Dib1 {
            width,
            height: height * 2,
            bpp,
            pixels,
            ..Dib1::default()
        }
        .dib()
    }

    #[test]
    fn and_mask_makes_pixels_transparent_without_alpha() {
        // 2 x 2, 24-bit; the AND mask clears the top-left and bottom-right pixels
        let colour = rows(&[&[1, 2, 3, 4, 5, 6], &[7, 8, 9, 10, 11, 12]]);
        // bottom row first: bottom-right set; then top row: top-left set
        let and = rows(&[&[0b0100_0000], &[0b1000_0000]]);
        let ico = container(1, &[(&icon_dib(24, 2, 2, &colour, &and), 1, 24)]);
        let image = decode_any(&ico, &Limits::default()).unwrap();
        // the first file row is the bottom of the image, stored B, G, R
        assert_eq!(
            image.pixels,
            [
                0, 0, 0, 0, 12, 11, 10, 255, //
                3, 2, 1, 255, 0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn thirty_two_bit_alpha_ignores_the_mask() {
        let colour = [0, 0, 255, 128];
        let and = [0xFF, 0, 0, 0];
        let ico = container(1, &[(&icon_dib(32, 1, 1, &colour, &and), 1, 32)]);
        let image = decode_any(&ico, &Limits::default()).unwrap();
        assert_eq!(image.pixels, [255, 0, 0, 128]);
    }

    #[test]
    fn thirty_two_bit_without_alpha_uses_the_mask() {
        let colour = [0, 0, 255, 0];
        let masked = container(
            1,
            &[(&icon_dib(32, 1, 1, &colour, &[0x80, 0, 0, 0]), 1, 32)],
        );
        let open = container(1, &[(&icon_dib(32, 1, 1, &colour, &[0, 0, 0, 0]), 1, 32)]);
        let limits = Limits::default();
        assert_eq!(decode_any(&masked, &limits).unwrap().pixels, [0, 0, 0, 0]);
        assert_eq!(decode_any(&open, &limits).unwrap().pixels, [255, 0, 0, 255]);
    }

    #[test]
    fn largest_entry_wins_and_png_entries_decode() {
        let png = |side: u32| {
            encode_png(&Image {
                width: side,
                height: side,
                pixels: vec![200; (side * side * 4) as usize],
            })
            .unwrap()
        };
        let small = icon_dib(24, 1, 1, &rows(&[&[1, 2, 3]]), &[0; 4]);
        let big = png(4);
        let ico = container(1, &[(&small, 1, 24), (&big, 1, 32), (&png(2), 1, 32)]);
        let limits = Limits::default();
        let image = decode_any(&ico, &limits).unwrap();
        assert_eq!((image.width, image.height), (4, 4));
        let entries = decode_icon_entries(&ico, &limits).unwrap();
        let sizes: Vec<_> = entries.iter().map(|e| e.image.width).collect();
        assert_eq!(sizes, [1, 4, 2]);
        assert_eq!(entries[1].bits_per_pixel, 32);
        assert!(entries.iter().all(|e| e.hotspot.is_none()));
    }

    #[test]
    fn deeper_entry_wins_a_size_tie() {
        let colour = icon_dib(24, 1, 1, &rows(&[&[9, 8, 7]]), &[0; 4]);
        let mono = Dib1 {
            width: 1,
            height: 2,
            bpp: 1,
            palette: vec![[0, 0, 0], [255, 255, 255]],
            pixels: rows(&[&[0x80], &[0]]),
            ..Dib1::default()
        }
        .dib();
        let ico = container(1, &[(&mono, 1, 1), (&colour, 1, 24)]);
        let image = decode_any(&ico, &Limits::default()).unwrap();
        assert_eq!(image.pixels, [7, 8, 9, 255]);
    }

    #[test]
    fn cursor_hotspots_come_from_the_directory() {
        let dib = icon_dib(24, 1, 1, &rows(&[&[1, 2, 3]]), &[0; 4]);
        let cur = container(2, &[(&dib, 7, 9)]);
        let entries = decode_icon_entries(&cur, &Limits::default()).unwrap();
        assert_eq!(entries[0].hotspot, Some((7, 9)));
    }

    #[test]
    fn missing_mask_leaves_the_image_opaque() {
        let dib = Dib1 {
            pixels: rows(&[&[1, 2, 3]]),
            height: 2,
            ..Dib1::default()
        }
        .dib();
        let ico = container(1, &[(&dib, 1, 24)]);
        let image = decode_any(&ico, &Limits::default()).unwrap();
        assert_eq!(image.pixels[3], 255);
    }

    #[test]
    fn entry_count_and_total_bytes_are_capped() {
        let dib = icon_dib(24, 2, 2, &rows(&[&[0; 6], &[0; 6]]), &[0; 8]);
        let ico = container(1, &[(&dib, 1, 24), (&dib, 1, 24), (&dib, 1, 24)]);
        let few = Limits {
            max_frames: 2,
            ..Limits::default()
        };
        assert_eq!(decode_icon_entries(&ico, &few), Err(Error::TooManyFrames));
        let small = Limits {
            max_total_bytes: 32,
            ..Limits::default()
        };
        assert_eq!(decode_icon_entries(&ico, &small), Err(Error::TooLarge));
    }

    #[test]
    fn sniff_wants_a_sane_directory() {
        assert!(sniff(&[0, 0, 1, 0, 1, 0]));
        assert!(sniff(&[0, 0, 2, 0, 3, 0]));
        assert!(!sniff(&[0, 0, 3, 0, 1, 0]));
        assert!(!sniff(&[0, 0, 1, 0, 0, 0]));
        assert!(!sniff(&[1, 0, 1, 0, 1, 0]));
        // the first image starting inside the directory
        let mut bad = container(1, &[(&[1, 2, 3, 4], 1, 1)]);
        bad[18..22].copy_from_slice(&2_u32.to_le_bytes());
        assert!(!sniff(&bad));
    }

    #[test]
    fn damaged_input_never_panics() {
        let png = encode_png(&Image {
            width: 2,
            height: 2,
            pixels: vec![5; 16],
        })
        .unwrap();
        let dib = icon_dib(
            24,
            2,
            2,
            &rows(&[&[1; 6], &[2; 6]]),
            &rows(&[&[0x40], &[0x80]]),
        );
        let ico = container(1, &[(&dib, 1, 24), (&png, 1, 32)]);
        let limits = Limits::default();
        assert!(decode_icon_entries(&ico, &limits).is_ok());
        for cut in 0..ico.len() {
            let _ = decode_icon_entries(&ico[..cut], &limits);
            let _ = decode_any(&ico[..cut], &limits);
        }
        for at in 0..ico.len() {
            for value in [0x00, 0x01, 0x7F, 0x80, 0xFF] {
                let mut copy = ico.clone();
                copy[at] = value;
                let _ = decode_icon_entries(&copy, &limits);
                let _ = decode_any(&copy, &limits);
            }
        }
    }
}
