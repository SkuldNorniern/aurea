//! Images shared by window icons and the clipboard: RGBA8 pixels, PNG on every build, and Windows
//! DIB and BMP with `clipboard`.

#[cfg(feature = "ui-core")]
use std::io;
#[cfg(feature = "ui-core")]
use std::path::Path;

use crate::{AureaError, AureaResult, Size};
use aurea_image::{Error as ImageError, Format, Limits, decode_into, sniff};

// Windows puts clipboard images in DIB; tests check it everywhere.
#[cfg(all(feature = "clipboard", any(windows, test)))]
mod dib;
mod png;

#[cfg(all(feature = "clipboard", any(windows, test)))]
pub(crate) use dib::{decode_dib, encode_dib};
pub(crate) use png::{decode_png, encode_png};

/// Tightly packed RGBA8 pixels in top-to-bottom rows, with straight alpha.
///
/// ```
/// use aurea::clipboard::ClipboardImage;
///
/// # fn main() -> aurea::AureaResult<()> {
/// let image = ClipboardImage::new((2, 1), vec![255, 0, 0, 255, 0, 0, 255, 128]);
/// let png = image.to_png()?;
/// assert_eq!(ClipboardImage::from_png(&png, 1 << 20)?, image);
/// assert_eq!(ClipboardImage::decode(&png, 1 << 20)?, image);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClipboardImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Pixel data, four bytes per pixel.
    pub rgba: Vec<u8>,
}

impl ClipboardImage {
    /// An image of `size` in pixels from straight RGBA8 bytes, `width * height * 4` of
    /// them.
    pub fn new(size: impl Into<Size<u32>>, rgba: Vec<u8>) -> Self {
        let Size { width, height } = size.into();
        Self {
            width,
            height,
            rgba,
        }
    }

    /// Encodes straight RGBA8 as PNG.
    pub fn to_png(&self) -> AureaResult<Vec<u8>> {
        encode_png(self)
    }

    /// Decodes PNG, JPEG, GIF, WebP or AVIF (the first frame of an animation), told apart by their
    /// signatures, on any thread. `max_bytes` limits the input and the decoded pixels. A photo stays
    /// as it is stored: `aurea_image::decode_upright` also turns it as its EXIF data says.
    pub fn decode(bytes: &[u8], max_bytes: usize) -> AureaResult<Self> {
        let mut rgba = Vec::new();
        let (width, height) = decode_pixels(bytes, max_bytes, &mut rgba)?;
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Decodes PNG on any thread.
    pub fn from_png(bytes: &[u8], max_bytes: usize) -> AureaResult<Self> {
        decode_png(bytes, max_bytes)
    }

    /// Replaces pixels from PNG, reusing this image's RGBA allocation when it
    /// fits. On failure the image becomes empty and keeps its allocation for a
    /// retry. `max_bytes` limits the input and the decoded pixels, each on its own.
    /// The decoder's working memory is not capped: about the pixels' size, twice
    /// that for a 16-bit PNG.
    pub fn decode_png_into(&mut self, bytes: &[u8], max_bytes: usize) -> AureaResult<()> {
        self.width = 0;
        self.height = 0;
        match decode_png_pixels(bytes, max_bytes, &mut self.rgba) {
            Ok((width, height)) => {
                self.width = width;
                self.height = height;
                Ok(())
            }
            Err(error) => {
                self.rgba.clear();
                Err(error)
            }
        }
    }
}

/// Decodes any format `aurea_image` reads into `rgba`. `max_bytes` caps the file and the RGBA
/// output alike, so the output is at most `max_bytes` long.
fn decode_pixels(bytes: &[u8], max_bytes: usize, rgba: &mut Vec<u8>) -> AureaResult<(u32, u32)> {
    decode_into(bytes, &limits(max_bytes), rgba).map_err(image_error)
}

pub(crate) fn limits(max_bytes: usize) -> Limits {
    Limits::default()
        .max_bytes(max_bytes)
        .max_side(u32::MAX)
        .max_pixels(u64::try_from(max_bytes / 4).unwrap_or(u64::MAX))
}

/// Decodes PNG only, the format of `from_png`.
fn decode_png_pixels(
    bytes: &[u8],
    max_bytes: usize,
    rgba: &mut Vec<u8>,
) -> AureaResult<(u32, u32)> {
    if sniff(bytes) != Some(Format::Png) {
        return Err(AureaError::ElementOperationFailed);
    }
    decode_pixels(bytes, max_bytes, rgba)
}

pub(crate) fn image_error(error: ImageError) -> AureaError {
    match error {
        ImageError::TooLarge => limit_error(),
        _ => AureaError::ElementOperationFailed,
    }
}

fn pixel_bytes(width: u32, height: u32, max_bytes: usize) -> AureaResult<usize> {
    if width == 0 || height == 0 {
        return Err(AureaError::ElementOperationFailed);
    }
    let bytes = usize::try_from(width)
        .ok()
        .and_then(|width| usize::try_from(height).ok()?.checked_mul(width))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(limit_error)?;
    if bytes > max_bytes || bytes > isize::MAX as usize {
        return Err(limit_error());
    }
    Ok(bytes)
}

#[cfg(all(feature = "clipboard", any(windows, test)))]
use std::fmt::Display;

#[cfg(all(feature = "clipboard", any(windows, test)))]
fn invalid(_: impl Display) -> AureaError {
    AureaError::ElementOperationFailed
}

/// Native error code when a read exceeds the caller's byte budget.
pub(crate) const READ_LIMIT_EXCEEDED: i32 = -6;

/// The error for a file at `path` that would not open or read.
#[cfg(feature = "ui-core")]
pub(crate) fn file_error(path: &Path, error: &io::Error) -> AureaError {
    match error.kind() {
        io::ErrorKind::NotFound => AureaError::file_not_found(path),
        _ => AureaError::PlatformError(error.raw_os_error().unwrap_or(-1)),
    }
}

pub(crate) fn limit_error() -> AureaError {
    AureaError::ReadLimitExceeded
}

#[cfg(test)]
#[cfg(feature = "clipboard")]
mod tests {
    use super::*;
    use std::thread;

    // PNG colour types
    const GRAY: u8 = 0;
    const RGB: u8 = 2;
    const GRAY_ALPHA: u8 = 4;
    const RGBA: u8 = 6;

    /// A PNG of `pixels` in any colour type and depth, rows unfiltered in one stored block: the
    /// encoder only writes RGBA8.
    fn png_pixels(width: u32, height: u32, color: u8, depth: u8, pixels: &[u8]) -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
            let start = out.len();
            out.extend(kind);
            out.extend(data);
            let mut crc = !0u32;
            for &byte in &out[start..] {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
                }
            }
            out.extend((!crc).to_be_bytes());
        }
        let row = pixels.len() / usize::try_from(height).unwrap();
        let mut raw = Vec::new();
        for line in pixels.chunks(row) {
            raw.push(0);
            raw.extend(line);
        }
        let (mut low, mut high) = (1u32, 0u32);
        for &byte in &raw {
            low = (low + u32::from(byte)) % 65_521;
            high = (high + low) % 65_521;
        }
        let len = u16::try_from(raw.len()).unwrap();
        let mut zlib = vec![0x78, 0x01, 1];
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend(&raw);
        zlib.extend((high << 16 | low).to_be_bytes());
        let mut header = Vec::new();
        header.extend(width.to_be_bytes());
        header.extend(height.to_be_bytes());
        header.extend([depth, color, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut out, b"IHDR", &header);
        chunk(&mut out, b"IDAT", &zlib);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn bmp_file(dib: &[u8], pixel_offset: usize, gap: usize) -> Vec<u8> {
        let mut bytes = vec![0; 14];
        bytes[..2].copy_from_slice(b"BM");
        bytes[10..14].copy_from_slice(
            &u32::try_from(14 + pixel_offset + gap)
                .unwrap()
                .to_le_bytes(),
        );
        bytes.extend_from_slice(&dib[..pixel_offset]);
        bytes.extend_from_slice(&vec![77; gap]);
        bytes.extend_from_slice(&dib[pixel_offset..]);
        let len = u32::try_from(bytes.len()).unwrap();
        bytes[2..6].copy_from_slice(&len.to_le_bytes());
        bytes
    }

    #[test]
    fn bmp_files_obey_offsets_alpha_orientation_and_file_bounds() {
        let image = sample();
        let dib = image.to_dib().unwrap();
        let file = bmp_file(&dib, 124, 7);
        assert_eq!(ClipboardImage::from_bmp(&file, 8192).unwrap(), image);
        assert_eq!(ClipboardImage::from_encoded(&file, 8192).unwrap(), image);
        let mut bottom_up = dib;
        bottom_up[8..12].copy_from_slice(&2i32.to_le_bytes());
        for x in 0..8 {
            bottom_up.swap(124 + x, 132 + x);
        }
        assert_eq!(
            ClipboardImage::from_bmp(&bmp_file(&bottom_up, 124, 0), 8192).unwrap(),
            image
        );
        assert_eq!(
            ClipboardImage::from_encoded(&image.to_png().unwrap(), 8192).unwrap(),
            image
        );
        assert!(matches!(
            ClipboardImage::from_encoded(b"\xff\xd8\xff", 8192),
            Err(AureaError::Unsupported { .. })
        ));
    }

    #[test]
    fn bmp_rejects_truncation_overlapping_offsets_and_budget_overflow() {
        let dib = sample().to_dib().unwrap();
        let file = bmp_file(&dib, 124, 7);
        for len in 0..file.len() {
            assert!(ClipboardImage::from_bmp(&file[..len], 8192).is_err());
        }
        let mut overlap = file.clone();
        overlap[10..14].copy_from_slice(&14u32.to_le_bytes());
        assert!(ClipboardImage::from_bmp(&overlap, 8192).is_err());
        assert!(ClipboardImage::from_bmp(&file, file.len() - 1).is_err());
    }

    #[test]
    fn png_expands_many_pixels_in_place_and_reuses_storage_after_failure() {
        let mut image = sample();
        image.rgba.reserve(4096);
        let storage = image.rgba.as_ptr();
        for color in [RGBA, RGB, GRAY, GRAY_ALPHA] {
            let mut source = Vec::new();
            let mut expected = Vec::new();
            for i in 0..17 * 9 {
                let v = u8::try_from(i * 37 % 256).unwrap();
                match color {
                    RGBA => {
                        source.extend([v, 30, 170, v]);
                        expected.extend([v, 30, 170, v]);
                    }
                    RGB => {
                        source.extend([v, 30, 170]);
                        expected.extend([v, 30, 170, 255]);
                    }
                    GRAY_ALPHA => {
                        source.extend([v, 255 - v]);
                        expected.extend([v, v, v, 255 - v]);
                    }
                    _ => {
                        source.push(v);
                        expected.extend([v, v, v, 255]);
                    }
                }
            }
            let bytes = png_pixels(17, 9, color, 8, &source);
            image.decode_png_into(&bytes, 8192).unwrap();
            assert_eq!(image.rgba, expected);
            assert_eq!(
                image.rgba.as_ptr(),
                storage,
                "reuse the existing RGBA allocation"
            );
        }
        assert!(image.decode_png_into(b"broken", 8192).is_err());
        assert_eq!((image.width, image.height, image.rgba.len()), (0, 0, 0));
        let bytes = png_pixels(1, 1, GRAY, 16, &[0xAB, 0xCD]);
        image.decode_png_into(&bytes, 8192).unwrap();
        assert_eq!(image.rgba, [0xAB, 0xAB, 0xAB, 255]);
        assert_eq!(image.rgba.as_ptr(), storage);
    }

    #[test]
    fn public_codecs_run_on_a_worker_and_obey_read_budgets() {
        thread::spawn(|| {
            let image = sample();
            let png = image.to_png().expect("PNG");
            let dib = image.to_dib().expect("DIB");
            assert_eq!(ClipboardImage::from_png(&png, 4096).unwrap(), image);
            assert_eq!(ClipboardImage::from_dib(&dib, 4096).unwrap(), image);
            assert!(ClipboardImage::from_png(&png, png.len() - 1).is_err());
            assert!(ClipboardImage::from_dib(&dib, dib.len() - 1).is_err());
            let large = ClipboardImage {
                width: 64,
                height: 64,
                rgba: vec![0; 64 * 64 * 4],
            };
            let png = large.to_png().unwrap();
            assert!(ClipboardImage::from_png(&png, 1024).is_err());
        })
        .join()
        .expect("worker");
    }

    fn sample() -> ClipboardImage {
        ClipboardImage {
            width: 2,
            height: 2,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0, 37, 49, 61, 1],
        }
    }

    #[test]
    fn png_and_dib_preserve_orientation_alpha_and_transparent_rgb() {
        let image = sample();
        assert_eq!(
            decode_png(&encode_png(&image).expect("PNG"), 4096).expect("decode"),
            image
        );
        let mut dib = encode_dib(&image).expect("DIB");
        assert_eq!(decode_dib(&dib, 4096).expect("decode"), image);
        dib[8..12].copy_from_slice(&2i32.to_le_bytes());
        for x in 0..8 {
            dib.swap(124 + x, 132 + x);
        }
        assert_eq!(decode_dib(&dib, 4096).expect("bottom-up"), image);
    }

    #[test]
    fn dib_rows_obey_padding_and_unmarked_rgb_is_opaque() {
        let mut dib = vec![0; 48];
        dib[..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1u32.to_le_bytes());
        dib[8..12].copy_from_slice(&2i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib[40..].copy_from_slice(&[255, 0, 0, 77, 0, 255, 0, 88]);
        assert_eq!(
            decode_dib(&dib, 4096).expect("24-bit").rgba,
            [0, 255, 0, 255, 0, 0, 255, 255]
        );
        assert_eq!(
            ClipboardImage::from_bmp(&bmp_file(&dib, 40, 11), 4096)
                .unwrap()
                .rgba,
            [0, 255, 0, 255, 0, 0, 255, 255]
        );
    }

    #[test]
    fn malformed_and_oversized_images_fail_before_pixel_allocation() {
        let image = sample();
        let mut dib = encode_dib(&image).expect("DIB");
        for len in 0..dib.len() {
            assert!(decode_dib(&dib[..len], 4096).is_err());
        }
        assert!(matches!(
            decode_dib(&dib, 15),
            Err(AureaError::ReadLimitExceeded)
        ));
        dib[4..8].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(matches!(
            decode_dib(&dib, 4096),
            Err(AureaError::ReadLimitExceeded)
        ));
    }

    #[test]
    fn invalid_png_and_source_pixels_are_rejected() {
        let image = sample();
        assert!(decode_png(b"not an image", 4096).is_err());
        assert!(matches!(
            decode_png(&encode_png(&image).expect("PNG"), 1),
            Err(AureaError::ReadLimitExceeded)
        ));
        assert!(
            encode_png(&ClipboardImage {
                width: 2,
                height: 2,
                rgba: vec![0; 3]
            })
            .is_err()
        );
    }
}
