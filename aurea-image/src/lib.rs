//! Decodes PNG, JPEG and GIF into straight RGBA8 under caps the caller states.
//!
//! Sizes are checked against [`Limits`] before memory is reserved for them, so a file cannot
//! make the decoder allocate more than the caller allowed.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

mod gif;
mod jpeg;
mod png;

use alloc::vec::Vec;
use aurea_compress::Error as Compress;

/// Caps applied before an image is decoded. The default is the wallpaper budget: 32 MiB of file,
/// 16384 pixels a side, and 16384 x 16384 pixels of RGBA8 (1 GiB) in all. An animation may also
/// hold 4096 frames and 1 GiB of RGBA8 across them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Longest encoded file accepted, in bytes.
    pub max_bytes: usize,
    /// Largest width or height accepted, in pixels.
    pub max_side: u32,
    /// Largest width times height accepted. The RGBA8 output is four bytes per pixel.
    pub max_pixels: u64,
    /// Most frames an animation may hold.
    pub max_frames: usize,
    /// Most RGBA8 bytes an animation may hold across all its frames.
    pub max_total_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 32 * 1024 * 1024,
            max_side: 16_384,
            max_pixels: 16_384 * 16_384,
            max_frames: 4096,
            max_total_bytes: 1024 * 1024 * 1024,
        }
    }
}

impl Limits {
    /// Bytes of RGBA8 for a `width` by `height` image, once it has passed the caps.
    fn rgba_len(&self, width: u32, height: u32) -> Result<usize, Error> {
        if width == 0 || height == 0 {
            return Err(Error::Damaged);
        }
        if width > self.max_side || height > self.max_side {
            return Err(Error::TooLarge);
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > self.max_pixels {
            return Err(Error::TooLarge);
        }
        usize::try_from(pixels * 4).map_err(|_| Error::TooLarge)
    }
}

/// Why an image was not decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Larger than the [`Limits`] allow, or its pixels could not be allocated.
    TooLarge,
    /// An animation with more frames than [`Limits::max_frames`] allows.
    TooManyFrames,
    /// Not a PNG, JPEG or GIF file.
    NotAnImage,
    /// A valid image in a feature this decoder does not read, such as arithmetic-coded JPEG.
    Unsupported,
    /// Truncated or internally inconsistent.
    Damaged,
}

impl From<Compress> for Error {
    fn from(error: Compress) -> Self {
        match error {
            Compress::Damaged => Self::Damaged,
            Compress::Unsupported => Self::Unsupported,
            Compress::TooLarge => Self::TooLarge,
        }
    }
}

/// A decoded image: `width * height` pixels, four bytes each, top row first, straight alpha.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Pixel data as R, G, B, A bytes.
    pub pixels: Vec<u8>,
}

/// One frame of an animation: the full canvas after the frame is drawn, and how long it stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The canvas as shown for this frame, the size of the logical screen.
    pub image: Image,
    /// How long the frame stays on screen, in milliseconds, as the file stores it.
    pub delay_ms: u32,
}

/// Every frame of an animated file, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Animation {
    /// Frames in display order. A still image is one frame with a delay of zero.
    pub frames: Vec<Frame>,
    /// Times the animation repeats after its first play, from the NETSCAPE2.0 extension. `Some(0)`
    /// loops forever; `None` means the file names no count and plays once.
    pub loop_count: Option<u16>,
}

/// The encoding of a file, told apart by its leading bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Portable Network Graphics.
    Png,
    /// JPEG (JFIF or Adobe), baseline or progressive Huffman.
    Jpeg,
    /// Graphics Interchange Format. [`decode`] reads the first frame; [`decode_animation`] reads all.
    Gif,
}

/// The format `bytes` starts with, or `None` when it starts with none of them.
#[must_use]
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(Format::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        Some(Format::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(Format::Gif)
    } else {
        None
    }
}

/// Encodes `image` as a PNG file: RGBA8 rows with no compression, so each row is stored
/// verbatim in deflate stored blocks.
pub fn encode_png(image: &Image) -> Result<Vec<u8>, Error> {
    png::encode(image)
}

/// Decodes `bytes` into a new [`Image`].
pub fn decode(bytes: &[u8], limits: &Limits) -> Result<Image, Error> {
    let mut pixels = Vec::new();
    let (width, height) = decode_into(bytes, limits, &mut pixels)?;
    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// Decodes `bytes` into `pixels`, reusing its allocation when it is large enough, and returns the
/// size. On error `pixels` holds unspecified contents.
pub fn decode_into(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge);
    }
    match sniff(bytes).ok_or(Error::NotAnImage)? {
        Format::Png => png::decode(bytes, limits, pixels),
        Format::Jpeg => jpeg::decode(bytes, limits, pixels),
        Format::Gif => gif::decode(bytes, limits, pixels),
    }
}

/// Decodes every frame of `bytes`. A GIF yields one [`Frame`] per image in the file; PNG and JPEG
/// yield their single image as one frame with a delay of zero. Area a GIF frame clears is
/// transparent black, whatever the file's background colour index says.
pub fn decode_animation(bytes: &[u8], limits: &Limits) -> Result<Animation, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge);
    }
    match sniff(bytes).ok_or(Error::NotAnImage)? {
        Format::Gif => gif::decode_animation(bytes, limits),
        Format::Png | Format::Jpeg => Ok(Animation {
            frames: alloc::vec![Frame {
                image: decode(bytes, limits)?,
                delay_ms: 0,
            }],
            loop_count: None,
        }),
    }
}
