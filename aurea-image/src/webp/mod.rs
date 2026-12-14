//! WebP: the RIFF container, the still image's header, and the alpha chunk. The pixel
//! decoders for lossless (VP8L) and lossy (VP8) data read what this module hands them, and
//! `animation` draws the frames of an animated file.

use crate::{Animation, Error, Frame, Image, Limits};
use alloc::vec::Vec;
use core::iter::from_fn;

mod alpha;
mod animation;
mod bits;
mod huffman;
mod lossless;
mod vp8;
mod wrap;
// rows as RFC 6386 lays them out
#[rustfmt::skip]
mod vp8_tables;

/// How an image's pixels are coded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coding<'a> {
    /// A VP8L bitstream: lossless, alpha in the stream.
    Lossless(&'a [u8]),
    /// A VP8 key frame: lossy YUV 4:2:0, alpha from the ALPH chunk if any.
    Lossy(&'a [u8]),
}

/// The parts of a still image, or of one animation frame, that the pixel decoders need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Still<'a> {
    pub width: u32,
    pub height: u32,
    pub coding: Coding<'a>,
    /// The ALPH chunk's payload, for lossy images with alpha.
    pub alpha: Option<&'a [u8]>,
}

const VP8X_ANIMATION: u8 = 0x02;

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The chunks of a RIFF body as tag and payload. One cut short is `Damaged`.
fn chunks(body: &[u8]) -> impl Iterator<Item = Result<(&[u8], &[u8]), Error>> {
    let mut at = 0;
    from_fn(move || {
        if at >= body.len() {
            return None;
        }
        let chunk = (|| {
            let header = body.get(at..at + 8).ok_or(Error::Damaged)?;
            let size = usize::try_from(le32(header, 4).ok_or(Error::Damaged)?)
                .map_err(|_| Error::Damaged)?;
            let data_end = (at + 8).checked_add(size).ok_or(Error::Damaged)?;
            let data = body.get(at + 8..data_end).ok_or(Error::Damaged)?;
            // Chunk payloads are padded to an even length.
            at = data_end + (size & 1);
            Ok((&header[..4], data))
        })();
        if chunk.is_err() {
            at = body.len();
        }
        Some(chunk)
    })
}

/// The RIFF body after the `WEBP` tag, or `NotAnImage` / `Damaged`.
fn riff_body(bytes: &[u8]) -> Result<&[u8], Error> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(Error::NotAnImage);
    }
    let riff_end = le32(bytes, 4)
        .and_then(|size| usize::try_from(size).ok())
        .and_then(|size| size.checked_add(8))
        .ok_or(Error::Damaged)?;
    if riff_end > bytes.len() || riff_end < 12 {
        return Err(Error::Damaged);
    }
    Ok(&bytes[12..riff_end])
}

/// The image in a run of chunks: the ALPH chunk, if any, and the VP8 or VP8L chunk after it.
/// `None` when the chunks hold no image.
fn image_in(body: &[u8]) -> Result<Option<Still<'_>>, Error> {
    let mut alpha = None;
    for chunk in chunks(body) {
        match chunk? {
            (b"ALPH", data) => alpha = Some(data),
            (b"VP8L", data) => return lossless_header(data).map(Some),
            (b"VP8 ", data) => return lossy_header(data, alpha.take()).map(Some),
            _ => {}
        }
    }
    Ok(None)
}

/// Reads the still image in a WebP file: its size, its coding, and its alpha.
///
/// An animation gives `Unsupported`, as it has no still image; [`animation`] reads it.
/// Damage and truncation give `Damaged`.
pub(crate) fn parse(bytes: &[u8]) -> Result<Still<'_>, Error> {
    let mut animated = false;
    let mut alpha = None;
    for chunk in chunks(riff_body(bytes)?) {
        match chunk? {
            (b"VP8X", data) => {
                animated |= data
                    .first()
                    .is_some_and(|flags| flags & VP8X_ANIMATION != 0);
            }
            (b"ANMF", _) => return Err(Error::Unsupported),
            (b"ALPH", data) => alpha = Some(data),
            (b"VP8L", data) => return lossless_header(data),
            (b"VP8 ", data) => return lossy_header(data, alpha.take()),
            _ => {}
        }
    }
    Err(if animated {
        Error::Unsupported
    } else {
        Error::Damaged
    })
}

/// Size and coding of a VP8L payload: the signature byte, then 14 bits of width minus one and
/// 14 bits of height minus one.
fn lossless_header(data: &[u8]) -> Result<Still<'_>, Error> {
    if data.first() != Some(&0x2F) {
        return Err(Error::Damaged);
    }
    let bits = le32(data, 1).ok_or(Error::Damaged)?;
    Ok(Still {
        width: (bits & 0x3FFF) + 1,
        height: ((bits >> 14) & 0x3FFF) + 1,
        coding: Coding::Lossless(data),
        // VP8L carries its own alpha; an ALPH chunk never applies to it.
        alpha: None,
    })
}

/// Size and coding of a VP8 payload: a 3-byte frame tag (bit 0 clear for a key frame), the start
/// code `9d 01 2a`, then 14 bits of width and of height, each with two scaling bits above.
fn lossy_header<'a>(data: &'a [u8], alpha: Option<&'a [u8]>) -> Result<Still<'a>, Error> {
    if data.len() < 10 || data[0] & 1 != 0 || data[3..6] != [0x9D, 0x01, 0x2A] {
        return Err(Error::Damaged);
    }
    Ok(Still {
        width: u32::from(le16(data, 6).ok_or(Error::Damaged)? & 0x3FFF),
        height: u32::from(le16(data, 8).ok_or(Error::Damaged)? & 0x3FFF),
        coding: Coding::Lossy(data),
        alpha,
    })
}

/// Decodes the still image into straight RGBA8 in `pixels`, returning its size. An animation
/// gives its first frame, composed on the canvas.
pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    match parse(bytes) {
        Ok(still) => decode_still(&still, limits, pixels),
        // only an animation has no still image to read
        Err(Error::Unsupported) => {
            let frame = animation::decode(bytes, limits, true)?
                .frames
                .swap_remove(0);
            *pixels = frame.image.pixels;
            Ok((frame.image.width, frame.image.height))
        }
        Err(error) => Err(error),
    }
}

/// Decodes every frame of the file; a still image is one frame.
pub(crate) fn decode_animation(bytes: &[u8], limits: &Limits) -> Result<Animation, Error> {
    match parse(bytes) {
        Err(Error::Unsupported) => animation::decode(bytes, limits, false),
        _ => {
            let mut pixels = Vec::new();
            let (width, height) = decode(bytes, limits, &mut pixels)?;
            Ok(Animation {
                frames: alloc::vec![Frame {
                    image: Image {
                        width,
                        height,
                        pixels,
                    },
                    delay_ms: 0,
                }],
                loop_count: None,
            })
        }
    }
}

/// Decodes one VP8 or VP8L image, with its alpha, into `pixels`.
fn decode_still(
    still: &Still<'_>,
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    limits.rgba_len(still.width, still.height)?;
    match still.coding {
        Coding::Lossless(data) => lossless::decode(data, still.width, still.height, pixels)?,
        Coding::Lossy(data) => {
            let size = vp8::decode(data, limits, pixels)?;
            if let Some(alpha) = still.alpha {
                alpha::apply(alpha, still.width as usize, still.height as usize, pixels)?;
            }
            return Ok(size);
        }
    }
    Ok((still.width, still.height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr::null_mut;
    use std::alloc::{GlobalAlloc, Layout, System};

    const LOSSLESS: &[u8] = include_bytes!("../../tests/corpus/webp_lossless.webp");
    const LOSSY: &[u8] = include_bytes!("../../tests/corpus/webp_lossy.webp");
    const LOSSY_ALPHA: &[u8] = include_bytes!("../../tests/corpus/webp_lossy_alpha.webp");

    #[test]
    fn lossless_file_reports_its_size_and_coding() {
        let still = parse(LOSSLESS).expect("parses");
        assert_eq!((still.width, still.height), (17, 13));
        assert!(matches!(still.coding, Coding::Lossless(_)));
        assert_eq!(still.alpha, None);
    }

    #[test]
    fn lossy_file_reports_its_size_and_coding() {
        let still = parse(LOSSY).expect("parses");
        assert_eq!((still.width, still.height), (17, 13));
        assert!(matches!(still.coding, Coding::Lossy(_)));
        assert_eq!(still.alpha, None);
    }

    #[test]
    fn lossy_alpha_file_carries_its_alph_chunk() {
        let still = parse(LOSSY_ALPHA).expect("parses");
        assert_eq!((still.width, still.height), (17, 13));
        assert!(matches!(still.coding, Coding::Lossy(_)));
        assert_eq!(still.alpha.map(|a| a.len()), Some(23));
    }

    #[test]
    fn truncated_files_are_damaged() {
        assert_eq!(parse(&LOSSY[..LOSSY.len() - 1]).err(), Some(Error::Damaged));
        assert_eq!(parse(&LOSSLESS[..20]).err(), Some(Error::Damaged));
    }

    #[test]
    fn vp8_tables_hold_the_rfc_values() {
        use super::vp8_tables::*;
        assert_eq!((DC_QUANT[0], DC_QUANT[127]), (4, 157));
        assert_eq!((AC_QUANT[0], AC_QUANT[127]), (4, 284));
        assert_eq!(
            KF_BMODE_PROBS[0][0],
            [231, 120, 48, 89, 115, 113, 120, 152, 112]
        );
        assert_eq!(KF_YMODE_PROBS, [145, 156, 163, 128]);
        assert_eq!(COEFF_TREE[0], -11);
        assert_eq!(ZIGZAG[15], 15);
        assert_eq!(PCAT6.len(), 11);
    }

    /// Refuses blocks of 512 MiB and up, as an allocator out of memory would.
    struct Stingy;

    // SAFETY: forwards every call to `System` unchanged, or returns null.
    unsafe impl GlobalAlloc for Stingy {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if layout.size() >= 512 << 20 {
                return null_mut();
            }
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if layout.size() >= 512 << 20 {
                return null_mut();
            }
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new: usize) -> *mut u8 {
            if new >= 512 << 20 {
                return null_mut();
            }
            unsafe { System.realloc(ptr, layout, new) }
        }
    }

    #[global_allocator]
    static ALLOC: Stingy = Stingy;

    /// A VP8L file of one transparent colour: no transforms, five one-symbol codes.
    fn one_colour(width: u64, height: u64) -> Vec<u8> {
        let mut bits = (width - 1) | (height - 1) << 14;
        for i in 0..5 {
            bits |= 1 << (35 + 4 * i);
        }
        let mut file = b"RIFF\x14\0\0\0WEBPVP8L\x08\0\0\0\x2f".to_vec();
        file.extend_from_slice(&bits.to_le_bytes()[..7]);
        file
    }

    #[test]
    fn small_one_colour_file_decodes() {
        let mut pixels = Vec::new();
        let size = decode(&one_colour(100, 100), &Limits::default(), &mut pixels);
        assert_eq!(size, Ok((100, 100)));
        assert_eq!(pixels.len(), 100 * 100 * 4);
    }

    #[test]
    fn failed_allocation_is_too_large() {
        let mut pixels = Vec::new();
        let result = decode(&one_colour(16384, 16384), &Limits::default(), &mut pixels);
        assert_eq!(result, Err(Error::TooLarge));
    }

    #[test]
    fn other_riff_files_are_not_images() {
        assert_eq!(
            parse(b"RIFF\x04\x00\x00\x00AVI ").err(),
            Some(Error::NotAnImage)
        );
    }
}
